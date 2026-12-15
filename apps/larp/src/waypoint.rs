//! Opt-in fallback for an empty or stale pause-map pick on Scarlett 1.0.2.1.
//! No controller remapping. The map schedules a read at +2 frames and
//! hands its result to the same action for all input devices.

use larp_loader::callhook::{self, Regs};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
const REQUEST: usize = 0x0232_39c4;
const APPLY: usize = 0x0232_51c5;
const CAMERA: usize = 0x0232_4020;
const PROJECT: usize = 0x0232_4f00;
static BASE: AtomicUsize = AtomicUsize::new(0);
static PENDING: Mutex<Option<Pick>> = Mutex::new(None);

#[derive(Clone, Copy)]
#[repr(C, align(16))]
struct Point([f32; 4]);

struct Pick {
    handler: usize,
    viewport: usize,
    frame: u32,
    at: Instant,
    point: Point,
}

fn valid(Point([x, y, z, _]): Point) -> bool {
    x.abs() < 50_000.0
        && y.abs() < 50_000.0
        && z.abs() < 5_000.0
        && (x != 0.0 || y != 0.0 || z != 0.0)
}

fn fallback(
    p: &Pick,
    handler: usize,
    viewport: usize,
    frame: u32,
    age: Duration,
    result: Point,
) -> bool {
    if p.handler != handler
        || p.viewport != viewport
        || p.frame != frame
        || age > Duration::from_millis(1200)
        || !valid(p.point)
    {
        return false;
    }
    let dx = p.point.0[0] - result.0[0];
    let dy = p.point.0[1] - result.0[1];
    // Keep close hits, including the height of the actual terrain.
    !valid(result) || dx * dx + dy * dy > 24.0 * 24.0
}

// SAFETY: the two verified call sites have a live map handler as their
// first argument. The title holds its camera and viewport for these calls.
unsafe fn exterior(base: usize, handler: usize) -> Option<usize> {
    unsafe {
        if handler == 0
            || *(handler as *const usize) != base + 0x061b_ae50
            || *((handler + 0x3c) as *const u8) == 0
            || *((handler + 0x48) as *const usize) == 0
            || *((handler + 0x7c) as *const u32) != 0
            || *((handler + 0xb2) as *const u8) != 0
        {
            return None;
        }
        let holder = *((handler + 0x30) as *const usize);
        if holder == 0 {
            return None;
        }
        let camera: unsafe extern "C" fn(usize) -> usize = std::mem::transmute(base + CAMERA);
        let cam = camera(holder);
        if cam == 0 || *((cam + 0x3cc) as *const u8) != 0 || *((cam + 0x450) as *const u32) != 0 {
            return None;
        }
        let vp = *((cam + 0x1c0) as *const usize);
        (vp != 0).then_some(vp)
    }
}

unsafe extern "C" fn request(regs: *mut Regs) {
    let base = BASE.load(Ordering::Acquire);
    // SAFETY: the title calls this for the primary action only, with a
    // live handler. Use the same projection as the map update at 0x232303a.
    let handler = unsafe { (*regs).rcx as usize };
    let pick = unsafe { exterior(base, handler) }.map(|viewport| {
        let mut point = Point([f32::NAN; 4]);
        // SAFETY: checked profile. The queue copies this frame into
        // viewport + 0x19a04 and the projection writes an aligned vector.
        let frame = unsafe {
            let project: unsafe extern "C" fn(usize, *mut Point) =
                std::mem::transmute(base + PROJECT);
            project(handler, &mut point);
            *((base + 0x0a94_37ac) as *const u32)
        };
        point.0[3] = 0.0;
        Pick {
            handler,
            viewport,
            frame,
            at: Instant::now(),
            point,
        }
    });
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = pick;
}

unsafe extern "C" fn apply(regs: *mut Regs) {
    let Some(pick) = PENDING.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return;
    };
    let base = BASE.load(Ordering::Acquire);
    // SAFETY: the primary action passes a writable, aligned copy of the
    // position on its stack. Its other marker action has its own copy.
    unsafe {
        let handler = (*regs).rcx as usize;
        let Some(viewport) = exterior(base, handler) else {
            return;
        };
        let frame = *((viewport + 0x19a04) as *const u32);
        let pos = (*regs).rdx as *mut Point;
        if fallback(&pick, handler, viewport, frame, pick.at.elapsed(), *pos) {
            *pos = pick.point;
            tracing::debug!("map: used cursor projection for free waypoint");
        }
    }
}

/// # Safety
/// The caller supplies a mapped title image with its verified hash before the title runs.
pub unsafe fn install(hash: &str, base: usize) {
    if hash != BUILD || std::env::var("LARP_MAP_PICK").as_deref() != Ok("1") {
        return;
    }
    // SAFETY: exact build above. Check both helpers and both direct calls
    // before publishing the base. A partial install cannot change a pick.
    unsafe {
        let matches = |at: usize, code: &[u8]| {
            std::slice::from_raw_parts((base + at) as *const u8, code.len()) == code
        };
        if !matches(
            CAMERA,
            &[
                0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0xe8, 0x45, 0x9c, 0xfe, 2,
            ],
        ) || !matches(
            PROJECT,
            &[0x56, 0x57, 0x48, 0x83, 0xec, 0x38, 0x48, 0x89, 0xcf],
        ) || !matches(REQUEST, &[0xe8, 0x87, 7, 0, 0])
            || !matches(0x0232_4150, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x50])
            || !matches(
                0x0232_5400,
                &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x81, 0xec],
            )
            || !matches(APPLY, &[0xe8, 0x36, 2, 0, 0])
        {
            tracing::warn!("map: unexpected waypoint code, leaving native picks alone");
            return;
        }
        BASE.store(base, Ordering::Release);
        let hooks = callhook::redirect_call(base + APPLY, base + 0x0232_5400, apply)
            .and_then(|()| callhook::redirect_call(base + REQUEST, base + 0x0232_4150, request));
        match hooks {
            Ok(()) => tracing::info!("map: free waypoint cursor fallback enabled"),
            Err(e) => tracing::warn!("map: no waypoint fallback ({e})"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_nearby_surface_hits_and_rejects_nonfinite_coordinates() {
        let p = Pick {
            handler: 1,
            viewport: 2,
            frame: 10,
            at: Instant::now(),
            point: Point([130.0, 50.0, 0.0, 0.0]),
        };
        let check = |result| fallback(&p, 1, 2, 10, Duration::from_millis(90), Point(result));
        assert!(!check([154.0, 50.0, 75.0, 0.0]));
        assert!(check([154.1, 50.0, 75.0, 0.0]));
        assert!(check([130.0, 50.0, f32::NAN, 0.0]));
        assert!(check([f32::INFINITY, 50.0, 0.0, 0.0]));
    }

    #[test]
    fn replaces_missing_or_distant_results_only_for_the_same_request() {
        let p = Pick {
            handler: 1,
            viewport: 2,
            frame: 10,
            at: Instant::now(),
            point: Point([130.0, 50.0, 0.0, 0.0]),
        };
        let empty = Point([0.0; 4]);
        let age = Duration::from_millis(100);
        assert!(fallback(&p, 1, 2, 10, age, empty));
        assert!(fallback(&p, 1, 2, 10, age, Point([300.0, 90.0, 1.0, 0.0])));
        assert!(!fallback(
            &p,
            1,
            2,
            10,
            age,
            Point([131.0, 51.0, 40.0, 0.0])
        ));
        assert!(!fallback(&p, 1, 2, 11, age, empty));
        assert!(!fallback(&p, 1, 3, 10, age, empty));
        assert!(!fallback(&p, 2, 2, 10, age, empty));
        assert!(!fallback(&p, 1, 2, 10, Duration::from_secs(2), empty));
        assert!(!fallback(
            &Pick {
                point: Point([f32::NAN; 4]),
                ..p
            },
            1,
            2,
            10,
            age,
            empty
        ));
    }
}
