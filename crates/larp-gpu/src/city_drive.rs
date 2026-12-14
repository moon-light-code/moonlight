//! Capture only the interval between confirmed vehicle movement and arrival.
use std::sync::{
    Mutex, MutexGuard, PoisonError,
    atomic::{AtomicBool, Ordering},
};
use std::time::Instant;

static ACTIVE: AtomicBool = AtomicBool::new(false);
static TIMES: Mutex<Vec<Instant>> = Mutex::new(Vec::new());

fn timestamps() -> MutexGuard<'static, Vec<Instant>> {
    TIMES.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn present(now: Instant) {
    if ACTIVE.load(Ordering::Relaxed) {
        let mut times = timestamps();
        if ACTIVE.load(Ordering::Relaxed) {
            times.push(now);
        }
    }
}

// Plugin callbacks run on the title script thread; never perform native calls on the renderer.
extern "C" fn moving() {
    timestamps().clear();
    ACTIVE.store(true, Ordering::Release);
}

extern "C" fn finished(arrived: i32) -> i32 {
    ACTIVE.store(false, Ordering::Release);
    let times = std::mem::take(&mut *timestamps());
    if arrived == 0 || times.len() < 2 {
        return 0;
    }
    match write_result(&times) {
        Ok(path) => {
            tracing::info!(?path, "city driving benchmark complete");
            1
        }
        Err(error) => {
            tracing::error!(%error, "city benchmark result failed");
            0
        }
    }
}

fn write_result(times: &[Instant]) -> std::io::Result<std::path::PathBuf> {
    use std::io::Write;
    let data = larp_core::Config::load()
        .map_err(std::io::Error::other)?
        .data_dir;
    let dir = data.join("benchmarks");
    std::fs::create_dir_all(&dir)?;
    let id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = dir.join(format!("ocean-beach-{id}.csv"));
    let mut file = std::io::BufWriter::new(std::fs::File::create_new(&path)?);
    let intervals: Vec<_> = times
        .windows(2)
        .map(|p| (p[1] - p[0]).as_secs_f64() * 1000.)
        .collect();
    let fps = intervals.len() as f64 / (times[times.len() - 1] - times[0]).as_secs_f64();
    writeln!(file, "frame,frametime_ms,run_avg_fps")?;
    for (i, ms) in intervals.iter().enumerate() {
        writeln!(file, "{},{ms:.4},{fps:.3}", i + 1)?;
    }
    file.flush()?;
    Ok(path)
}

pub fn request() -> Result<(), &'static str> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    type Request = unsafe extern "C" fn(extern "C" fn(), extern "C" fn(i32) -> i32) -> i32;
    // The mod loader retains plugins until shutdown. This export only queues the request.
    unsafe {
        let module = GetModuleHandleA(c"VodkaCityDrive.asi".as_ptr().cast());
        if module.is_null() {
            return Err("Install the CityDrive plugin and ViceHook to drive the route.");
        }
        let proc = GetProcAddress(module, c"CityDriveRequestV1".as_ptr().cast())
            .ok_or("Incompatible CityDrive plugin.")?;
        let request: Request = std::mem::transmute(proc);
        if request(moving, finished) == 0 {
            return Err("A city drive is already running.");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancelled_drives_discard_only_the_active_interval_even_after_poisoning() {
        assert!(
            std::panic::catch_unwind(|| {
                let _guard = timestamps();
                panic!("simulate a poisoned timestamp buffer");
            })
            .is_err()
        );
        assert!(TIMES.is_poisoned());
        let now = Instant::now();
        present(now);
        assert!(timestamps().is_empty());
        moving();
        present(now);
        present(now + std::time::Duration::from_millis(16));
        assert_eq!(timestamps().len(), 2);
        assert_eq!(finished(0), 0);
        present(now);
        assert!(timestamps().is_empty());
    }
}
