use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Off,
    Report,
    Watchdog,
}

pub(super) fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(
        || match std::env::var("LARP_CARD_WAIT").as_deref().map(str::trim) {
            Ok("0" | "off") => Mode::Off,
            Ok("report") => Mode::Report,
            _ => Mode::Watchdog,
        },
    )
}

fn bound() -> Option<Duration> {
    static SECONDS: OnceLock<u64> = OnceLock::new();
    let seconds = *SECONDS.get_or_init(|| {
        std::env::var("LARP_CARD_WAIT_BOUND_S")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(30)
    });
    (seconds != 0).then(|| Duration::from_secs(seconds))
}

/// Waits in one-second slices so removal and a stuck GPU are recognized
/// before the title's own watchdog times out.
pub(super) fn wait(event: HANDLE, what: &str, on_slow: impl FnOnce()) {
    let mode = mode();
    let start = Instant::now();
    let bound = bound();
    let mut on_slow = Some(on_slow);
    loop {
        let slice = if mode == Mode::Watchdog {
            1000
        } else {
            INFINITE
        };
        // SAFETY: the caller owns this event for the duration of the wait.
        let result = unsafe { WaitForSingleObject(event, slice) };
        if result == WAIT_OBJECT_0 {
            let elapsed = start.elapsed();
            if elapsed >= Duration::from_secs(1) {
                tracing::warn!(what, ms = elapsed.as_millis() as u64, "card wait ended");
            }
            return;
        }
        if result != WAIT_TIMEOUT {
            super::fail(format_args!(
                "card wait for {what} failed ({:#x})",
                result.0
            ));
        }
        // SAFETY: a plain query on the live device.
        if let Some(host) = super::host()
            && unsafe { host.device.GetDeviceRemovedReason() }.is_err()
        {
            super::fail(format_args!(
                "host GPU device removed while waiting for {what}"
            ));
        }
        let elapsed = start.elapsed();
        if bound.is_some_and(|bound| elapsed >= bound) {
            let context = format!(
                "card wait for {what} exceeded LARP_CARD_WAIT_BOUND_S after {} s, submissions started {}, finished {}",
                elapsed.as_secs(),
                super::started(),
                super::finished(),
            );
            crate::stall::say(&context);
            super::fail(format_args!("{context}"));
        }
        if elapsed >= Duration::from_secs(5)
            && let Some(on_slow) = on_slow.take()
        {
            on_slow();
        }
    }
}

/// A CPU-side wait for the card at least this long is described once
/// ([`long_wait`]): which queue and fence value it waited on (#1411).
pub(super) const LONG_WAIT_MS: u64 = 500;

/// At most one long-wait line in this many milliseconds.
const LONG_WAIT_EVERY_MS: u64 = 10_000;

/// What a long wait waited on, for the log.
pub(super) struct LongWait<'a> {
    pub why: &'a str,
    pub queue: &'a str,
    pub flight: u64,
    pub awaited: u64,
    pub completed: u64,
    pub lists: usize,
}

/// The first of `flights` (queue, number, awaited fence, lists), oldest
/// first: the one a wait is behind until it lands.
pub(super) fn front(
    mut flights: impl Iterator<Item = (usize, u64, u64, usize)>,
) -> Option<(usize, u64, u64, usize)> {
    flights.next()
}

/// The text of a long-wait line.
pub(super) fn describe_long(ms: u64, w: &LongWait<'_>) -> String {
    format!(
        "{ms} ms waiting for {} on the {} queue: flight {}, fence awaited {} completed {} ({} behind), {} lists",
        w.why,
        w.queue,
        w.flight,
        w.awaited,
        w.completed,
        w.awaited.saturating_sub(w.completed),
        w.lists,
    )
}

/// Whether a long-wait line may be said at `now_ms` (rate limit).
fn long_allowed(last: &std::sync::atomic::AtomicU64, now_ms: u64) -> bool {
    use std::sync::atomic::Ordering;
    let before = last.load(Ordering::Relaxed);
    if before != 0 && now_ms.saturating_sub(before) < LONG_WAIT_EVERY_MS {
        return false;
    }
    last.compare_exchange(before, now_ms.max(1), Ordering::Relaxed, Ordering::Relaxed)
        .is_ok()
}

/// Says a wait of `ms` (at least [`LONG_WAIT_MS`]) and what it waited on,
/// rate-limited. Only a log line: nothing waits differently.
pub(super) fn long_wait(ms: u64, w: &LongWait<'_>) {
    static START: OnceLock<Instant> = OnceLock::new();
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if ms < LONG_WAIT_MS {
        return;
    }
    let now_ms = START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1;
    if long_allowed(&LAST, now_ms) {
        tracing::warn!("long gpu wait: {}", describe_long(ms, w));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_a_long_wait() {
        let w = LongWait {
            why: "a read back",
            queue: "compute",
            flight: 42,
            awaited: 100,
            completed: 97,
            lists: 3,
        };
        assert_eq!(
            describe_long(4184, &w),
            "4184 ms waiting for a read back on the compute queue: flight 42, fence awaited 100 completed 97 (3 behind), 3 lists"
        );
    }

    #[test]
    fn picks_the_front_flight() {
        assert_eq!(front([(1, 7, 70, 2), (0, 8, 80, 1)].into_iter()), Some((1, 7, 70, 2)));
        assert_eq!(front(std::iter::empty()), None);
    }

    #[test]
    fn rate_limits_long_waits() {
        let last = std::sync::atomic::AtomicU64::new(0);
        assert!(long_allowed(&last, 5));
        assert!(!long_allowed(&last, 5 + LONG_WAIT_EVERY_MS - 1));
        assert!(long_allowed(&last, 5 + LONG_WAIT_EVERY_MS));
    }
}
