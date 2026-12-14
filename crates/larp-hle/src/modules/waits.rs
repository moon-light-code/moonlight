//! The title's `Sleep`, passed to the host with the call's place in the
//! title noted for the frame's waits (`larp_gpu::framewaits`): its
//! polls sleep where its render thread ends a frame and where one of its
//! pools has run out, and only the place tells those apart.
//! With `LARP_HLE_PROFILE=1`, also time the title's synchronization calls.
#![allow(non_snake_case)]

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use windows_sys::Win32::Foundation::{FILETIME, GetLastError, HANDLE, SetLastError};
use windows_sys::Win32::System::Threading;

use super::apu::workers;
use crate::{HleExport, HleModule, hle_export, runtime};

/// `Sleep(ms)`: the return address is the place, and it is on the stack
/// only here, before any frame of ours.
#[unsafe(naked)]
extern "system" fn Sleep<const PROFILE: bool, const TIMED: bool>(_ms: u32) {
    core::arch::naked_asm!("mov rdx, [rsp]", "jmp {from}", from = sym sleep_from::<PROFILE, TIMED>)
}

/// `Sleep(ms)` called from `caller`.
extern "system" fn sleep_from<const PROFILE: bool, const TIMED: bool>(ms: u32, caller: usize) {
    let mut error = if PROFILE {
        unsafe { GetLastError() }
    } else {
        0
    };
    // An offset past the image's end is a caller above the title, and
    // reads as one.
    let place = runtime::main_image()
        .and_then(|base| caller.checked_sub(base))
        .unwrap_or(0);
    larp_gpu::framewaits::title_sleep(place, ms, || {
        let sleep = || {
            let host_sleep = || unsafe { Threading::Sleep(ms) };
            if TIMED {
                workers::timed_sleep(place, ms, host_sleep);
            } else {
                host_sleep();
            }
        };
        if PROFILE {
            unsafe { SetLastError(error) };
            let call = if ms == 0 {
                Call::SleepZero
            } else {
                Call::Sleep
            };
            measure(call, sleep);
            error = unsafe { GetLastError() };
        } else {
            sleep();
        }
    });
    if PROFILE {
        unsafe { SetLastError(error) };
    }
}

static PROFILE_TICKS: AtomicBool = AtomicBool::new(false);

pub(crate) fn module() -> HleModule {
    let profile = std::env::var_os("LARP_HLE_PROFILE").is_some_and(|v| v == "1");
    PROFILE_TICKS.store(profile, Relaxed);
    module_with_profile(profile)
}

/// The simulation includes waits made by the update thread. Its time
/// overlaps those counters and excludes the driver's pre-tick sleep.
pub fn simulation_tick<T>(tick: impl FnOnce() -> T) -> T {
    if PROFILE_TICKS.load(Relaxed) {
        measure(Call::Simulation, tick)
    } else {
        tick()
    }
}

fn module_with_profile(profile: bool) -> HleModule {
    let mut exports = vec![HleExport {
        name: "Sleep",
        address: match (profile, workers::timing_enabled()) {
            (false, false) => Sleep::<false, false> as *const () as usize,
            (false, true) => Sleep::<false, true> as *const () as usize,
            (true, false) => Sleep::<true, false> as *const () as usize,
            (true, true) => Sleep::<true, true> as *const () as usize,
        },
    }];
    if profile {
        add_profile_exports(&mut exports);
    }
    HleModule {
        name: "waits",
        dlls: if profile {
            &[
                "kernel32.dll",
                "kernelbase.dll",
                "api-ms-win-core-synch-*",
                "api-ms-win-core-processthreads-*",
            ]
        } else {
            &["kernel32.dll", "kernelbase.dll", "api-ms-win-core-synch-*"]
        },
        exports,
    }
}

macro_rules! profile_calls {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $ret:ty;)*) => {
        enum Call { SleepZero, Sleep, Simulation, $($name,)* Count }
        static TOTALS: [(&str, Totals); Call::Count as usize] = [
            ("Sleep(0)", Totals::new()),
            ("Sleep(>0)", Totals::new()),
            ("Simulation tick (inclusive)", Totals::new()),
            $((stringify!($name), Totals::new()),)*
        ];

        fn add_profile_exports(exports: &mut Vec<HleExport>) {
            $(
                extern "system" fn $name($($arg: $ty),*) -> $ret {
                    // SAFETY: the title supplies the same arguments as for the host import.
                    measure(Call::$name, || unsafe { Threading::$name($($arg),*) })
                }
                exports.push(hle_export!($name));
            )*
        }
    };
}

profile_calls! {
    WaitForSingleObject(handle: HANDLE, ms: u32) -> u32;
    WaitForSingleObjectEx(handle: HANDLE, ms: u32, alertable: i32) -> u32;
    WaitForMultipleObjects(count: u32, handles: *const HANDLE, all: i32, ms: u32) -> u32;
    WaitForMultipleObjectsEx(count: u32, handles: *const HANDLE, all: i32, ms: u32, alertable: i32) -> u32;
    SignalObjectAndWait(signal: HANDLE, wait: HANDLE, ms: u32, alertable: i32) -> u32;
    SleepEx(ms: u32, alertable: i32) -> u32;
    SwitchToThread() -> i32;
    SetEvent(event: HANDLE) -> i32;
    ResetEvent(event: HANDLE) -> i32;
    ReleaseSemaphore(handle: HANDLE, count: i32, previous: *mut i32) -> i32;
    ReleaseMutex(handle: HANDLE) -> i32;
}

struct Totals {
    calls: AtomicU64,
    wall_ns: AtomicU64,
    max_ns: AtomicU64,
    cpu_ticks: AtomicU64,
    cpu_samples: AtomicU64,
}

impl Totals {
    const fn new() -> Self {
        Self {
            calls: AtomicU64::new(0),
            wall_ns: AtomicU64::new(0),
            max_ns: AtomicU64::new(0),
            cpu_ticks: AtomicU64::new(0),
            cpu_samples: AtomicU64::new(0),
        }
    }

    fn record(&self, ns: u64, before: Option<u64>, after: Option<u64>) {
        self.wall_ns.fetch_add(ns, Relaxed);
        self.max_ns.fetch_max(ns, Relaxed);
        if let Some((start, end)) = before.zip(after)
            && let Some(ticks) = end.checked_sub(start)
        {
            self.cpu_ticks.fetch_add(ticks, Relaxed);
            self.cpu_samples.fetch_add(1, Relaxed);
        }
        self.calls.fetch_add(1, Relaxed);
    }
}

fn thread_ticks() -> Option<u64> {
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: the current thread and four writable FILETIMEs, in 100 ns units.
    let ok = unsafe {
        Threading::GetThreadTimes(
            Threading::GetCurrentThread(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    (ok != 0).then(|| ticks(kernel) + ticks(user))
}

static START: OnceLock<Instant> = OnceLock::new();
static LAST_REPORT: AtomicU64 = AtomicU64::new(0);

fn measure<T>(call: Call, host: impl FnOnce() -> T) -> T {
    // Successful calls can leave the incoming error untouched. Neither clock
    // queries nor logging may change what the title sees.
    let incoming = unsafe { GetLastError() };
    let start = START.get_or_init(Instant::now);
    let before = thread_ticks();
    let began = Instant::now();
    unsafe { SetLastError(incoming) };
    let result = host();
    let outgoing = unsafe { GetLastError() };
    let end = Instant::now();
    let after = thread_ticks();
    let (_, totals) = &TOTALS[call as usize];
    totals.record((end - began).as_nanos() as u64, before, after);
    let seconds = (end - *start).as_secs();
    let last = LAST_REPORT.load(Relaxed);
    if seconds >= last + 5
        && LAST_REPORT
            .compare_exchange(last, seconds, Relaxed, Relaxed)
            .is_ok()
    {
        report();
    }
    unsafe { SetLastError(outgoing) };
    result
}

pub(super) fn report() {
    let Some(start) = START.get() else { return };
    let error = unsafe { GetLastError() };
    let elapsed_ms = start.elapsed().as_millis() as u64;
    for (api, totals) in &TOTALS {
        let calls = totals.calls.load(Relaxed);
        if calls != 0 {
            tracing::info!(
                api = *api,
                elapsed_ms,
                calls,
                wall_ms = totals.wall_ns.load(Relaxed) as f64 / 1e6,
                max_us = totals.max_ns.load(Relaxed) as f64 / 1e3,
                thread_cpu_ms = totals.cpu_ticks.load(Relaxed) as f64 / 1e4,
                cpu_samples = totals.cpu_samples.load(Relaxed),
                "HLE profile: cumulative across title threads"
            );
        }
    }
    unsafe { SetLastError(error) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totals_keep_waits_even_when_cpu_time_is_unavailable() {
        let totals = Totals::new();
        totals.record(800, Some(10), Some(14));
        totals.record(100, None, Some(25));
        totals.record(400, Some(30), None);
        totals.record(200, Some(35), Some(32));
        assert_eq!(totals.calls.load(Relaxed), 4);
        assert_eq!(totals.wall_ns.load(Relaxed), 1500);
        assert_eq!(totals.max_ns.load(Relaxed), 800);
        assert_eq!(totals.cpu_ticks.load(Relaxed), 4);
        assert_eq!(totals.cpu_samples.load(Relaxed), 1);
    }

    #[test]
    fn concurrent_waits_sum_thread_time_and_keep_the_longest_wait() {
        let totals = Totals::new();
        std::thread::scope(|scope| {
            for ns in [100, 200, 300, 400] {
                let totals = &totals;
                scope.spawn(move || {
                    for _ in 0..1000 {
                        totals.record(ns, Some(50), Some(51));
                    }
                });
            }
        });
        assert_eq!(totals.calls.load(Relaxed), 4000);
        assert_eq!(totals.wall_ns.load(Relaxed), 1_000_000);
        assert_eq!(totals.max_ns.load(Relaxed), 400);
        assert_eq!(totals.cpu_ticks.load(Relaxed), 4000);
    }

    #[test]
    fn disabled_profile_only_overrides_sleep() {
        let off = module_with_profile(false);
        assert_eq!(off.exports.len(), 1);
        assert_eq!(off.exports[0].name, "Sleep");
        let on = module_with_profile(true);
        assert_ne!(off.exports[0].address, on.exports[0].address);
        assert!(on.serves("api-ms-win-core-synch-l1-2-0.dll"));
        assert!(on.exports.iter().any(|e| e.name == "WaitForSingleObject"));
    }

    #[test]
    fn profiled_semaphore_preserves_host_result_and_last_error() {
        use windows_sys::Win32::Foundation::{CloseHandle, ERROR_TOO_MANY_POSTS, WAIT_OBJECT_0};

        let on = module_with_profile(true);
        let export = on
            .exports
            .iter()
            .find(|e| e.name == "ReleaseSemaphore")
            .unwrap();
        // SAFETY: the registered import has this ABI. The handle is live until CloseHandle.
        unsafe {
            let release: extern "system" fn(HANDLE, i32, *mut i32) -> i32 =
                std::mem::transmute(export.address);
            let handle = Threading::CreateSemaphoreW(std::ptr::null(), 0, 1, std::ptr::null());
            assert!(!handle.is_null());
            let mut previous = -1;
            SetLastError(1234);
            let direct = Threading::ReleaseSemaphore(handle, 1, &mut previous);
            let expected = GetLastError();
            assert_eq!(Threading::WaitForSingleObject(handle, 0), WAIT_OBJECT_0);
            previous = -1;
            SetLastError(1234);
            let result = release(handle, 1, &mut previous);
            let error = GetLastError();
            assert_eq!((result, error, previous), (direct, expected, 0));
            let failed = release(handle, 1, &mut previous);
            let error = GetLastError();
            assert_ne!(CloseHandle(handle), 0);
            assert_eq!((failed, error), (0, ERROR_TOO_MANY_POSTS));
        }
    }
}
