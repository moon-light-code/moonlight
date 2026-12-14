//! ANR FG (Apex Neural Rendering frame generation, `apex-compute/ANR`)
//! as a frame generator beside DLSS, run through NVIDIA Streamline: the
//! layer's DLSS frame generation ([`crate::dlssfg`], [`crate::streamline`])
//! stays exactly as it is, and only the NGX feature Streamline's DLSS-G
//! plugin makes is ANR's instead of NVIDIA's. Streamline then shows and paces
//! ANR's frames as it does NVIDIA's (with Reflex), which the layer's own
//! pacer cannot do on a title the card cannot keep up with: its presents wait
//! on the graphics queue behind the title's next frame.
//!
//! ANR's provider is a DLL with NGX's exports (`nvngx_dlssg.dll` in its
//! release), built to stand in for NVIDIA's DLSS-G under a Streamline host
//! (OptiScaler's `FGNvngxReplacement` loads it the same way). Streamline's
//! `sl.common.dll` looks NGX's D3D12 functions up by name
//! (`GetProcAddress`); the layer hooks that lookup when `sl.interposer.dll`
//! loads `sl.common.dll` ([`hook_interposer`]) and answers `CreateFeature`,
//! `EvaluateFeature` and `ReleaseFeature` with its own ([`ngx_create`] and the
//! rest). A frame generation feature made while ANR is chosen ([`route`]) is
//! made by the provider, with Streamline's own parameter map, and its
//! evaluations and release go to the provider by its handle; everything else
//! goes to NGX as before. Switching DLSS and ANR from the menu makes
//! Streamline release its feature and make it again ([`crate::dlssfg`]).
//!
//! On a native D3D12 title the provider runs its network on a Vulkan device
//! of its own on the same card, copies the inputs into shared textures and
//! hooks the D3D12 queue to wait for and signal shared fences. That hook stays
//! for the rest of the run, so the provider is loaded only when ANR first
//! makes a feature ([`api`]), never at start. Its crash reporter would take
//! the faults the layer makes on purpose (the console's instructions it
//! emulates) for crashes: its exception handler is registered last and its
//! unhandled-exception filter refused ([`redirect_import`]).
//!
//! The files: `LARP_ANR_PATH`, else the folder `anr` beside the program,
//! holding the release's `dlssg` folder as it is (the provider with its
//! `kernels`, `programs`, `adapters`, tables and `nr_fg.ini`), which the
//! launcher's Runtimes page installs (package `anr`). The provider is
//! loaded from a copy named `anr_fg.dll` beside it, made when missing or out
//! of date, so that NGX hooks looking for NVIDIA's `nvngx_dlssg.dll` by name
//! (the MFG Unlocker's, the DLSS INT8 package's) cannot take it for NVIDIA's.
//! `LARP_ANR_KEEP_NAME=1` loads `nvngx_dlssg.dll` as it is.

use std::ffi::{CStr, c_char, c_void};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, OnceLock};

/// `NVSDK_NGX_Feature_FrameGeneration`.
const FEATURE_FRAME_GENERATION: i32 = 11;
/// `NVSDK_NGX_Version_API`.
const NGX_VERSION_API: u32 = 0x15;
/// `NVSDK_NGX_Result_FAIL_FeatureNotFound`.
const NGX_FEATURE_NOT_FOUND: u32 = 0xBAD0_0004;
/// As ANR's own `nr-replay`: an application id needs NVIDIA's updater to map
/// a project id, which a provider has no use for.
const APP_ID: u64 = 1;

/// The file the release names the provider, and the copy it is loaded from.
const PROVIDER: &str = "nvngx_dlssg.dll";
const PROVIDER_COPY: &str = "anr_fg.dll";

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

type InitExt = unsafe extern "C" fn(app_id: u64, data_path: *const u16, device: *mut c_void, version: u32, info: *const c_void) -> u32;
type Populate = unsafe extern "C" fn(params: *mut c_void) -> u32;
type Create = unsafe extern "C" fn(list: *mut c_void, feature: i32, params: *mut c_void, handle: *mut *mut c_void) -> u32;
type Evaluate = unsafe extern "C" fn(list: *mut c_void, handle: *const c_void, params: *mut c_void, progress: *const c_void) -> u32;
type Release = unsafe extern "C" fn(handle: *mut c_void) -> u32;

/// The provider's exports, once loaded and set up on the host device.
struct Api {
    populate: Option<Populate>,
    create: Create,
    evaluate: Evaluate,
    release: Release,
    /// The file loaded and its size, for the log and the menu.
    path: PathBuf,
    version: String,
}

static API: OnceLock<Result<Api, String>> = OnceLock::new();

/// The folder of ANR's files.
fn folder() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("LARP_ANR_PATH").filter(|d| !d.is_empty()) {
        return Some(dir.into());
    }
    Some(std::env::current_exe().ok()?.parent()?.join("anr"))
}

/// Whether ANR can be chosen, or why not: its files (the provider is not
/// loaded) and the hook on Streamline's NGX lookups.
pub(crate) fn available() -> Result<(), String> {
    let dir = folder().ok_or("no folder for its files")?;
    if !(dir.join(PROVIDER).is_file() || dir.join(PROVIDER_COPY).is_file()) {
        return Err(format!(
            "no provider in {}: put the ANR FG release's `dlssg` folder there (nvngx_dlssg.dll with its kernels, \
             programs and adapters) or point LARP_ANR_PATH to it",
            dir.display()
        ));
    }
    // (NGX's functions themselves may be looked up only when Streamline makes
    // its first feature; [`ngx_create`] says who made it.)
    if !SL_COMMON_HOOKED.load(Relaxed) {
        return Err("Streamline's NGX lookups were not hooked (sl.common.dll was not loaded through the interposer's \
                    hooked loads, or imports no GetProcAddress)"
            .to_owned());
    }
    Ok(())
}

/// The provider, loaded and set up at the first call; why not, after.
fn api() -> Result<&'static Api, String> {
    API.get_or_init(load).as_ref().map_err(Clone::clone)
}

/// The provider's file and size, once loaded.
pub(crate) fn provider() -> Option<String> {
    API.get().and_then(|a| a.as_ref().ok()).map(|a| format!("{} ({})", a.path.display(), a.version))
}

/// Whether frame generation features Streamline makes from now on are ANR's.
static ROUTED: AtomicBool = AtomicBool::new(false);

/// Chooses who makes the frame generation feature Streamline makes next: ANR
/// (true) or NVIDIA's DLSS-G. A feature already made keeps its maker until
/// Streamline releases it.
pub(crate) fn route(anr: bool) {
    if ROUTED.swap(anr, Relaxed) != anr {
        tracing::info!(anr, "ANR frame generation: Streamline's next frame generation feature is made by {}", if anr { "ANR" } else { "NVIDIA's DLSS-G" });
    }
}

/// Whether ANR is chosen to make Streamline's frame generation feature.
pub(crate) fn routed() -> bool {
    ROUTED.load(Relaxed)
}

/// Handles of the features the provider made (their evaluations and release
/// go to it).
static HANDLES: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Whether a feature of ANR's is live now (it generates Streamline's frames).
pub(crate) fn live() -> bool {
    !held(&HANDLES).is_empty()
}

/// NGX's functions as `sl.common.dll` found them (0: not looked up through
/// the hook).
static REAL_CREATE: AtomicUsize = AtomicUsize::new(0);
static REAL_EVALUATE: AtomicUsize = AtomicUsize::new(0);
static REAL_RELEASE: AtomicUsize = AtomicUsize::new(0);

/// Why ANR could not make Streamline's frame generation feature, once it
/// could not ([`crate::dlssfg`] gives ANR up for the run on it).
static FAILED: OnceLock<String> = OnceLock::new();

/// Why ANR failed to make its feature in this run, if it did.
pub(crate) fn failed() -> Option<&'static str> {
    FAILED.get().map(String::as_str)
}

/// `NVSDK_NGX_D3D12_CreateFeature` as Streamline calls it.
unsafe extern "C" fn ngx_create(list: *mut c_void, feature: i32, params: *mut c_void, handle: *mut *mut c_void) -> u32 {
    if feature == FEATURE_FRAME_GENERATION && ROUTED.load(Relaxed) {
        // SAFETY: Streamline's own arguments, passed on.
        return match unsafe { create_anr(list, params, handle) } {
            Ok(result) => result,
            // No fallback to NVIDIA's in this call: the provider may have
            // written into Streamline's map already. The failure goes back to
            // Streamline, and ANR is given up for the run.
            Err((result, why)) => {
                if FAILED.set(why.clone()).is_ok() {
                    tracing::error!("ANR frame generation: {why}; Streamline's frame generation feature is not made");
                }
                result
            }
        };
    }
    let real = REAL_CREATE.load(Relaxed);
    if real == 0 {
        return NGX_FEATURE_NOT_FOUND;
    }
    // SAFETY: NGX's function of that name, with Streamline's arguments.
    let result = unsafe { std::mem::transmute::<usize, Create>(real)(list, feature, params, handle) };
    if feature == FEATURE_FRAME_GENERATION {
        tracing::info!(result = format_args!("{result:#x}"), "ANR frame generation: Streamline's frame generation feature made by NVIDIA's DLSS-G");
    }
    result
}

/// Makes Streamline's frame generation feature with the provider; else the
/// result to give Streamline and why.
///
/// SAFETY: Streamline's arguments to `CreateFeature`.
unsafe fn create_anr(list: *mut c_void, params: *mut c_void, handle: *mut *mut c_void) -> Result<u32, (u32, String)> {
    let api = api().map_err(|why| (NGX_FEATURE_NOT_FOUND, why))?;
    if let Some(populate) = api.populate {
        // The provider's own values and callbacks (the most frames it
        // generates, its settings callback) into Streamline's map, as its
        // hosts give it before the feature is made.
        // SAFETY: Streamline's live map.
        let result = unsafe { populate(params) };
        if !crate::dlss::succeeded(result) {
            tracing::warn!(result = format_args!("{result:#x}"), "ANR frame generation: PopulateParameters_Impl failed; going on");
        }
    }
    // SAFETY: as the function says.
    let result = unsafe { (api.create)(list, FEATURE_FRAME_GENERATION, params, handle) };
    // SAFETY: Streamline's out pointer, just written or not.
    let made = if handle.is_null() { std::ptr::null_mut() } else { unsafe { *handle } };
    if !crate::dlss::succeeded(result) || made.is_null() {
        if !made.is_null() {
            // A handle written despite the failure is the provider's to let go.
            // SAFETY: a handle the provider just gave, released once.
            let released = unsafe { (api.release)(made) };
            // SAFETY: Streamline's out pointer, not null here.
            unsafe { *handle = std::ptr::null_mut() };
            tracing::warn!(released = format_args!("{released:#x}"), "ANR frame generation: released the handle a failed CreateFeature wrote");
        }
        let why = format!("the provider's CreateFeature returned {result:#x} with handle {made:p}");
        return Err((if crate::dlss::succeeded(result) { NGX_FEATURE_NOT_FOUND } else { result }, why));
    }
    held(&HANDLES).push(made as usize);
    tracing::info!(
        handle = format_args!("{made:p}"),
        provider = %api.path.display(),
        version = %api.version,
        handlers_moved_last = HANDLERS_MOVED.load(Relaxed),
        "ANR frame generation: Streamline's frame generation feature made by ANR; Streamline shows and paces its frames"
    );
    Ok(result)
}

fn is_anr(handle: *const c_void) -> bool {
    !handle.is_null() && held(&HANDLES).contains(&(handle as usize))
}

/// `NVSDK_NGX_D3D12_EvaluateFeature` as Streamline calls it.
unsafe extern "C" fn ngx_evaluate(list: *mut c_void, handle: *const c_void, params: *mut c_void, progress: *const c_void) -> u32 {
    if is_anr(handle)
        && let Ok(api) = api()
    {
        static FIRST: AtomicBool = AtomicBool::new(true);
        if FIRST.swap(false, Relaxed) {
            tracing::info!("ANR frame generation: first evaluation through Streamline");
        }
        // SAFETY: Streamline's arguments, for a feature the provider made.
        let result = unsafe { (api.evaluate)(list, handle, params, progress) };
        if !crate::dlss::succeeded(result) {
            static SAID: AtomicU32 = AtomicU32::new(0);
            if SAID.fetch_add(1, Relaxed) < 3 {
                tracing::error!(result = format_args!("{result:#x}"), "ANR frame generation: an evaluation failed (said 3 times)");
            }
        }
        return result;
    }
    let real = REAL_EVALUATE.load(Relaxed);
    if real == 0 {
        return NGX_FEATURE_NOT_FOUND;
    }
    // SAFETY: NGX's function of that name, with Streamline's arguments.
    unsafe { std::mem::transmute::<usize, Evaluate>(real)(list, handle, params, progress) }
}

/// `NVSDK_NGX_D3D12_ReleaseFeature` as Streamline calls it.
unsafe extern "C" fn ngx_release(handle: *mut c_void) -> u32 {
    if is_anr(handle)
        && let Ok(api) = api()
    {
        held(&HANDLES).retain(|h| *h != handle as usize);
        // SAFETY: a feature the provider made, released once.
        let result = unsafe { (api.release)(handle) };
        tracing::info!(result = format_args!("{result:#x}"), "ANR frame generation: Streamline released ANR's feature");
        return result;
    }
    let real = REAL_RELEASE.load(Relaxed);
    if real == 0 {
        return NGX_FEATURE_NOT_FOUND;
    }
    // SAFETY: NGX's function of that name, with Streamline's argument.
    unsafe { std::mem::transmute::<usize, Release>(real)(handle) }
}

/// `sl.common.dll`'s `GetProcAddress`: NGX's three feature functions are
/// answered with the layer's ([`ngx_create`] and the rest), the real ones
/// kept for them.
unsafe extern "system" fn sl_get_proc(module: *mut c_void, name: *const u8) -> Option<unsafe extern "system" fn() -> isize> {
    use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
    // SAFETY: Streamline's own call, passed on.
    let real = unsafe { GetProcAddress(module, name) }?;
    // An ordinal is a number below 64K in the pointer's place.
    if (name as usize) >> 16 == 0 {
        return Some(real);
    }
    // SAFETY: a terminated name, as GetProcAddress takes it.
    let wanted = unsafe { CStr::from_ptr(name.cast()) }.to_bytes();
    let (slot, ours): (&AtomicUsize, usize) = match wanted {
        b"NVSDK_NGX_D3D12_CreateFeature" => (&REAL_CREATE, ngx_create as *const () as usize),
        b"NVSDK_NGX_D3D12_EvaluateFeature" => (&REAL_EVALUATE, ngx_evaluate as *const () as usize),
        b"NVSDK_NGX_D3D12_ReleaseFeature" => (&REAL_RELEASE, ngx_release as *const () as usize),
        _ => return Some(real),
    };
    let previous = slot.swap(real as usize, Relaxed);
    if previous == 0 {
        tracing::info!(function = %String::from_utf8_lossy(wanted), "ANR frame generation: Streamline's NGX function answered by the layer");
    }
    // SAFETY: one of the layer's functions with NGX's signature, returned in
    // GetProcAddress's type as the system returns every export.
    Some(unsafe { std::mem::transmute::<usize, unsafe extern "system" fn() -> isize>(ours) })
}

/// Whether `sl.common.dll`'s lookups are hooked.
static SL_COMMON_HOOKED: AtomicBool = AtomicBool::new(false);

/// After the interposer loaded a module: `sl.common.dll`'s `GetProcAddress`
/// goes through [`sl_get_proc`].
fn after_interposer_load(module: *mut c_void) {
    use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
    if module.is_null() || SL_COMMON_HOOKED.load(Relaxed) {
        return;
    }
    let mut name = [0u16; 520];
    // SAFETY: a loaded module and a buffer of that many characters.
    let n = unsafe { GetModuleFileNameW(module, name.as_mut_ptr(), name.len() as u32) } as usize;
    let path = String::from_utf16_lossy(&name[..n.min(name.len())]);
    if !path.to_ascii_lowercase().ends_with("\\sl.common.dll") {
        return;
    }
    // SAFETY: a module the loader just loaded, its imports filled.
    if unsafe { redirect_import(module, b"GetProcAddress", sl_get_proc as *const c_void) } {
        SL_COMMON_HOOKED.store(true, Relaxed);
        tracing::info!(path, "ANR frame generation: Streamline's NGX lookups hooked (ANR can make its frame generation feature)");
    } else {
        tracing::warn!(path, "ANR frame generation: sl.common.dll imports no GetProcAddress; ANR cannot be chosen");
    }
}

type LoadExW = unsafe extern "system" fn(*const u16, *mut c_void, u32) -> *mut c_void;
type LoadW = unsafe extern "system" fn(*const u16) -> *mut c_void;

unsafe extern "system" fn interposer_load_ex(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void {
    // SAFETY: the interposer's own call, passed on.
    let module = unsafe { windows_sys::Win32::System::LibraryLoader::LoadLibraryExW(name, file, flags) };
    after_interposer_load(module);
    module
}

unsafe extern "system" fn interposer_load(name: *const u16) -> *mut c_void {
    // SAFETY: the interposer's own call, passed on.
    let module = unsafe { windows_sys::Win32::System::LibraryLoader::LoadLibraryW(name) };
    after_interposer_load(module);
    module
}

/// Hooks `interposer`'s module loads (`sl.interposer.dll`, just loaded,
/// before `slInit`) so that `sl.common.dll`'s NGX lookups go through the
/// layer once it is loaded. Only where ANR's files are there.
pub(crate) fn hook_interposer(interposer: *mut c_void) {
    let Some(dir) = folder() else { return };
    if !(dir.join(PROVIDER).is_file() || dir.join(PROVIDER_COPY).is_file()) {
        return;
    }
    // SAFETY: the interposer, loaded with its imports filled.
    let (ex, plain) = unsafe {
        (
            redirect_import(interposer, b"LoadLibraryExW", interposer_load_ex as LoadExW as *const c_void),
            redirect_import(interposer, b"LoadLibraryW", interposer_load as LoadW as *const c_void),
        )
    };
    tracing::info!(load_library_ex = ex, load_library = plain, "ANR frame generation: Streamline's plugin loads hooked");
}

/// What runs right after the provider is loaded, before it is set up
/// (`apps/larp`: the console's instructions emulated ahead of the crash
/// reporter it may have put first while loading).
static AFTER_LOAD: OnceLock<fn()> = OnceLock::new();

/// Sets what runs right after the provider is loaded.
pub fn on_provider_loaded(after: fn()) {
    let _ = AFTER_LOAD.set(after);
}

/// How many vectored handlers the provider registered through its imports
/// (each moved to the end of the chain), and whether it asked for the
/// unhandled-exception filter (refused).
static HANDLERS_MOVED: AtomicU32 = AtomicU32::new(0);
static FILTER_REFUSED: AtomicBool = AtomicBool::new(false);

type VectoredHandler = windows_sys::Win32::System::Diagnostics::Debug::PVECTORED_EXCEPTION_HANDLER;
type TopFilter = windows_sys::Win32::System::Diagnostics::Debug::LPTOP_LEVEL_EXCEPTION_FILTER;

/// The provider's `AddVectoredExceptionHandler`: its handler goes last, so
/// the layer's own (the console's instructions emulated, memory watched by
/// faults) take what is theirs before its crash reporter sees anything.
unsafe extern "system" fn add_handler_last(_first: u32, handler: VectoredHandler) -> *mut c_void {
    HANDLERS_MOVED.fetch_add(1, Relaxed);
    // SAFETY: the provider's own handler, registered as it asked but last.
    unsafe { windows_sys::Win32::System::Diagnostics::Debug::AddVectoredExceptionHandler(0, handler) }
}

/// The provider's `SetUnhandledExceptionFilter`: refused, the layer's filter
/// (its crash log) stays.
unsafe extern "system" fn keep_filter(_filter: TopFilter) -> TopFilter {
    FILTER_REFUSED.store(true, Relaxed);
    None
}

/// Points `module`'s imports of `name` from KERNEL32 at `to`; false where it
/// has no such import.
///
/// SAFETY: `module` is a loaded image whose import table the loader has
/// filled.
unsafe fn redirect_import(module: *mut c_void, name: &[u8], to: *const c_void) -> bool {
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    let base = module.cast::<u8>();
    // SAFETY: the image's headers and import directory, as the loader laid
    // them out (`IMAGE_DOS_HEADER`, `IMAGE_NT_HEADERS64`,
    // `IMAGE_IMPORT_DESCRIPTOR`, thunks of 8 bytes).
    unsafe {
        let read_u32 = |at: usize| base.add(at).cast::<u32>().read_unaligned();
        let nt = read_u32(0x3c) as usize;
        // OptionalHeader at nt + 24; DataDirectory[1] (imports) at +120 in PE32+.
        let imports = read_u32(nt + 24 + 120) as usize;
        if imports == 0 {
            return false;
        }
        let mut found = false;
        let mut desc = imports;
        loop {
            let (names, dll, slots) = (read_u32(desc) as usize, read_u32(desc + 12) as usize, read_u32(desc + 16) as usize);
            if dll == 0 {
                break;
            }
            let dll_name = CStr::from_ptr(base.add(dll).cast::<c_char>());
            if dll_name.to_bytes().eq_ignore_ascii_case(b"KERNEL32.dll") {
                let lookup = if names != 0 { names } else { slots };
                let mut i = 0;
                loop {
                    let entry = base.add(lookup + i * 8).cast::<u64>().read_unaligned();
                    if entry == 0 {
                        break;
                    }
                    // By name (the high bit clear): a hint, then the name.
                    if entry >> 63 == 0 && CStr::from_ptr(base.add(entry as usize + 2).cast::<c_char>()).to_bytes() == name {
                        let slot = base.add(slots + i * 8).cast::<usize>();
                        let mut old = 0;
                        if VirtualProtect(slot.cast(), 8, PAGE_READWRITE, &mut old) != 0 {
                            slot.write_unaligned(to as usize);
                            VirtualProtect(slot.cast(), 8, old, &mut old);
                            found = true;
                        }
                    }
                    i += 1;
                }
            }
            desc += 20;
        }
        found
    }
}

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().chain(Some(0)).collect()
}

/// The file to load: the copy under [`PROVIDER_COPY`], made again from the
/// release's file when missing or when that file is newer or another size.
fn provider_file() -> Result<PathBuf, String> {
    let dir = folder().ok_or("no folder for its files")?;
    let original = dir.join(PROVIDER);
    let copy = dir.join(PROVIDER_COPY);
    let keep_name = matches!(std::env::var("LARP_ANR_KEEP_NAME").as_deref().map(str::trim), Ok("1"));
    if !original.is_file() {
        return if copy.is_file() { Ok(copy) } else { Err(format!("no {}", original.display())) };
    }
    if keep_name {
        return Ok(original);
    }
    let stale = match (std::fs::metadata(&original), std::fs::metadata(&copy)) {
        (Ok(o), Ok(c)) => o.len() != c.len() || o.modified().ok() > c.modified().ok(),
        _ => true,
    };
    if stale {
        std::fs::copy(&original, &copy).map_err(|e| format!("could not copy {} to {}: {e}", original.display(), copy.display()))?;
        tracing::info!(from = %original.display(), to = %copy.display(), "ANR frame generation: provider copied under its own name");
    }
    Ok(copy)
}

/// What identifies the release's provider in the log: its size in bytes
/// (each beta's DLL differs).
fn file_version(path: &std::path::Path) -> String {
    std::fs::metadata(path).map_or_else(|_| "?".to_owned(), |m| format!("{} bytes", m.len()))
}

fn load() -> Result<Api, String> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
    let host = crate::host::host().ok_or("no host device")?;
    let path = provider_file()?;
    let version = file_version(&path);
    let name = wide(path.as_os_str());
    host.log_video_memory("right before ANR frame generation's provider is loaded");
    // SAFETY: a terminated full path; its folder is searched for what it loads.
    let module = unsafe { LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
    if module.is_null() {
        return Err(format!("{} would not load: {}", path.display(), std::io::Error::last_os_error()));
    }
    // Its crash reporter (a vectored handler it puts first, and the
    // unhandled-exception filter) would take the faults the layer makes on
    // purpose for crashes: what it registers from now on goes last, and the
    // emulation of the console's instructions goes ahead of anything it
    // registered while loading.
    // SAFETY: a module the loader just loaded, its imports filled.
    let (handler, filter) = unsafe {
        (
            redirect_import(module, b"AddVectoredExceptionHandler", add_handler_last as *const c_void),
            redirect_import(module, b"SetUnhandledExceptionFilter", keep_filter as *const c_void),
        )
    };
    if let Some(after) = AFTER_LOAD.get() {
        after();
    }
    tracing::info!(
        handler_import_redirected = handler,
        filter_import_redirected = filter,
        "ANR frame generation: provider loaded; its exception handlers go behind the layer's"
    );
    let export = |name: &CStr| {
        // SAFETY: a loaded module and a terminated name.
        unsafe { GetProcAddress(module, name.as_ptr().cast()) }
            .map(|f| f as *const c_void)
            .ok_or_else(|| format!("{} has no {}", path.display(), name.to_string_lossy()))
    };
    // SAFETY: each export is the provider's function of that name, with NGX's
    // signature (`nvsdk_ngx.h`; `__cdecl`, the Win64 convention).
    let (init, populate, create, evaluate, release) = unsafe {
        (
            std::mem::transmute::<*const c_void, InitExt>(export(c"NVSDK_NGX_D3D12_Init_Ext")?),
            export(c"NVSDK_NGX_D3D12_PopulateParameters_Impl").ok().map(|f| std::mem::transmute::<*const c_void, Populate>(f)),
            std::mem::transmute::<*const c_void, Create>(export(c"NVSDK_NGX_D3D12_CreateFeature")?),
            std::mem::transmute::<*const c_void, Evaluate>(export(c"NVSDK_NGX_D3D12_EvaluateFeature")?),
            std::mem::transmute::<*const c_void, Release>(export(c"NVSDK_NGX_D3D12_ReleaseFeature")?),
        )
    };
    let data = wide(std::env::temp_dir().as_os_str());
    use windows::core::Interface;
    // SAFETY: the host device (the one Streamline was given), which lives as
    // long as the process; no feature info, as `nr-replay` gives a provider.
    let result = unsafe { init(APP_ID, data.as_ptr(), host.device.as_raw(), NGX_VERSION_API, std::ptr::null()) };
    host.log_video_memory("right after ANR frame generation's provider is set up");
    if !crate::dlss::succeeded(result) {
        return Err(format!("{} Init_Ext returned {result:#x}", path.display()));
    }
    tracing::info!(
        path = %path.display(),
        version,
        handlers_moved_last = HANDLERS_MOVED.load(Relaxed),
        filter_refused = FILTER_REFUSED.load(Relaxed),
        "ANR frame generation: provider loaded and set up on the host device"
    );
    Ok(Api { populate, create, evaluate, release, path, version })
}
