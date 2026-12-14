//! Opt-in end-to-end mouse turn latency tracking (`LARP_LATENCY=1`).
//!
//! Tracks each raw mouse report from arrival through consumption by the title
//! (or by Frame Warp, when active) to DXGI display refresh via
//! `IDXGISwapChain::GetFrameStatistics`, falling back to GPU submission
//! completion (`turn to GPU`) when matching refresh statistics are unavailable.
//!
//! The per-report attribution and dual flip/GPU window logic is adapted from
//! `src/pc_latency.h` in `chasmlol/reflex2-framewarp-reshade`:
//!
//! MIT License
//!
//! Copyright (c) 2026 chasmlol
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy
//! of this software and associated documentation files (the "Software"), to deal
//! in the Software without restriction, including without limitation the rights
//! to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
//! copies of the Software, and to permit persons to whom the Software is
//! furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in all
//! copies or substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
//! IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
//! FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
//! AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//! LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//! OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
//! SOFTWARE.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Dxgi::{DXGI_FRAME_STATISTICS, IDXGISwapChain3};

/// Sampling interval for the F9 overlay readout (1 s rolling window).
const WINDOW_US: u64 = 1_000_000;
/// Periodic log interval (5 s, matching Frame Warp telemetry).
const LOG_US: u64 = 5_000_000;
/// Maximum accepted end-to-end sample and staleness timeout (500 ms).
const MAX_SAMPLE_US: u64 = 500_000;
/// Maximum report sequence gap accepted in one picture.
const MAX_REPORT_GAP: u64 = 1024;
/// Number of in-flight presented pictures tracked for flip/GPU completion.
const PENDING_SLOTS: usize = 32;
/// Ring buffer capacity for raw mouse report timestamps (power of two).
const ARRIVED_LEN: usize = 8192;
/// Maximum per-picture samples retained per 5 s log interval.
const MAX_LOG_SAMPLES: usize = 4096;
/// Bit marking synthetic immediate GPU completion signals (`Host::execute` sync path).
const SYNTHETIC_BIT: u64 = 1 << 63;

/// Whether `LARP_LATENCY` opt-in turn latency measurement is enabled (off by default).
#[inline]
pub fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var("LARP_LATENCY").ok().is_some_and(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "on" | "true" | "yes"
            )
        })
    })
}

/// Live turn latency readout for the F9 overlay.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    /// Mean report-to-end latency over the last window, in microseconds (`0` = no reading).
    pub us: u32,
    /// `true` when measured to DXGI `SyncQPCTime`; `false` when falling back to GPU completion.
    pub flip: bool,
}

impl Reading {
    #[inline]
    fn pack(self) -> u64 {
        (u64::from(self.flip) << 32) | u64::from(self.us)
    }

    #[inline]
    fn unpack(bits: u64) -> Self {
        Self {
            us: bits as u32,
            flip: (bits >> 32) != 0,
        }
    }
}

#[cfg(windows)]
fn qpc_clock() -> (i64, i64) {
    use windows_sys::Win32::System::Performance::{
        QueryPerformanceCounter, QueryPerformanceFrequency,
    };
    static CLOCK: OnceLock<(i64, i64)> = OnceLock::new();
    *CLOCK.get_or_init(|| {
        let mut freq = 0i64;
        let mut now = 0i64;
        // SAFETY: valid pointers to local i64s.
        unsafe {
            QueryPerformanceFrequency(&mut freq);
            QueryPerformanceCounter(&mut now);
        }
        let freq = freq.max(1);
        // Anchor 1 second before init so every valid converted timestamp is >= 1.
        let base = now.saturating_sub(freq);
        (base, freq)
    })
}

#[cfg(windows)]
fn qpc_to_us(qpc: i64) -> u64 {
    let (base, freq) = qpc_clock();
    if qpc <= base {
        return 0;
    }
    ((qpc - base) as u128 * 1_000_000 / freq as u128) as u64
}

/// Monotonic timestamp in microseconds on the same QPC clock as `DXGI_FRAME_STATISTICS::SyncQPCTime`.
/// Always returns `>= 1` on Windows.
pub(crate) fn now_us() -> u64 {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Performance::QueryPerformanceCounter;
        let _ = qpc_clock();
        let mut now = 0i64;
        // SAFETY: valid pointer to local i64.
        unsafe { QueryPerformanceCounter(&mut now) };
        qpc_to_us(now).max(1)
    }
    #[cfg(not(windows))]
    {
        static START: OnceLock<std::time::Instant> = OnceLock::new();
        START
            .get_or_init(std::time::Instant::now)
            .elapsed()
            .as_micros() as u64
            + 1_000_000
    }
}

/// Per-report arrival timestamps in microseconds (`0` = empty or discarded).
static ARRIVED: [AtomicU64; ARRIVED_LEN] = [const { AtomicU64::new(0) }; ARRIVED_LEN];
static NEWEST_REPORT: AtomicU64 = AtomicU64::new(0);
static CONSUMED_REPORT: AtomicU64 = AtomicU64::new(0);

/// Timestamps a newly arrived raw mouse motion report and returns its 1-based sequence ID.
pub(crate) fn record_mouse() -> u64 {
    let seq = NEWEST_REPORT.fetch_add(1, Ordering::AcqRel) + 1;
    let ts = now_us();
    ARRIVED[(seq as usize) & (ARRIVED_LEN - 1)].store(ts, Ordering::Release);
    seq
}

/// Marks all mouse reports arrived so far as consumed by the title's look pull.
pub(crate) fn consume_mouse() -> u64 {
    let newest = NEWEST_REPORT.load(Ordering::Acquire);
    CONSUMED_REPORT.store(newest, Ordering::Release);
    newest
}

/// Clears unconsumed mouse reports so paused/menu/stale motions are never charged.
pub(crate) fn discard_mouse() {
    let newest = NEWEST_REPORT.load(Ordering::Acquire);
    let consumed = CONSUMED_REPORT.load(Ordering::Acquire);
    if newest > consumed {
        let start = if newest - consumed > ARRIVED_LEN as u64 {
            newest - ARRIVED_LEN as u64 + 1
        } else {
            consumed + 1
        };
        for r in start..=newest {
            ARRIVED[(r as usize) & (ARRIVED_LEN - 1)].store(0, Ordering::Release);
        }
        CONSUMED_REPORT.store(newest, Ordering::Release);
    }
}

#[inline]
pub(crate) fn consumed_report() -> u64 {
    CONSUMED_REPORT.load(Ordering::Acquire)
}

fn motion_arrival(newest: u64, report: u64) -> u64 {
    if report == 0 || report > newest || newest - report >= (ARRIVED_LEN as u64 - 2) {
        return 0;
    }
    ARRIVED[(report as usize) & (ARRIVED_LEN - 1)].load(Ordering::Acquire)
}

/// Per-list game report tracking from upscaler dispatch -> queue submit -> present.
static PENDING_REPORTS: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());
static PENDING_REPORTS_ANY: AtomicBool = AtomicBool::new(false);
static SUBMITTED_REPORT: AtomicU64 = AtomicU64::new(0);

pub(crate) fn dispatched(title_list: crate::object::This) {
    if !enabled() {
        return;
    }
    let key = crate::list::submitted_as(title_list) as usize;
    if key == 0 {
        return;
    }
    let report = consumed_report();
    let mut pending = PENDING_REPORTS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, existing)) = pending.iter_mut().find(|(k, _)| *k == key) {
        *existing = report;
    } else {
        pending.push((key, report));
    }
    PENDING_REPORTS_ANY.store(true, Ordering::Release);
}

pub(crate) fn discard_recording(list: crate::object::This) {
    if !enabled() || !PENDING_REPORTS_ANY.load(Ordering::Acquire) {
        return;
    }
    let key = list as usize;
    let mut pending = PENDING_REPORTS.lock().unwrap_or_else(|e| e.into_inner());
    pending.retain(|(k, _)| *k != key);
    PENDING_REPORTS_ANY.store(!pending.is_empty(), Ordering::Release);
}

pub(crate) fn submitted(lists: &[crate::object::This]) {
    if !enabled() || !PENDING_REPORTS_ANY.load(Ordering::Acquire) {
        return;
    }
    let mut pending = PENDING_REPORTS.lock().unwrap_or_else(|e| e.into_inner());
    for &list in lists {
        let key = list as usize;
        if let Some(idx) = pending.iter().position(|(k, _)| *k == key) {
            let report = pending.remove(idx).1;
            SUBMITTED_REPORT.store(report, Ordering::Release);
        }
    }
    PENDING_REPORTS_ANY.store(!pending.is_empty(), Ordering::Release);
}

pub(crate) fn take_submitted_report() -> u64 {
    let report = SUBMITTED_REPORT.swap(0, Ordering::AcqRel);
    if report != 0 {
        report
    } else {
        consumed_report()
    }
}

/// Completion timestamps for GPU submissions (`flown` or synthetic IDs).
static HAS_PENDING_SIGNALS: AtomicBool = AtomicBool::new(false);
static SIGNAL_DONE: Mutex<VecDeque<(u64, u64)>> = Mutex::new(VecDeque::new());
static SYNTHETIC_SIGNAL: AtomicU64 = AtomicU64::new(SYNTHETIC_BIT);

fn register_signal(signal: u64, initial_done_us: u64, is_flown: bool) {
    let mut queue = SIGNAL_DONE.lock().unwrap_or_else(|e| e.into_inner());
    let done_us = if initial_done_us == 0 && is_flown && crate::host::finished() >= signal {
        now_us()
    } else {
        initial_done_us
    };
    if queue.len() >= 64 {
        queue.pop_front();
    }
    queue.push_back((signal, done_us));
    if done_us == 0 {
        HAS_PENDING_SIGNALS.store(true, Ordering::Release);
    }
}

fn completed_signal(signal: u64) -> u64 {
    let queue = SIGNAL_DONE.lock().unwrap_or_else(|e| e.into_inner());
    queue
        .iter()
        .rev()
        .find(|(sig, _)| *sig == signal)
        .map_or(0, |(_, done)| *done)
}

/// Records the host timestamp when GPU submissions up to `last_finished` land.
pub(crate) fn submissions_completed(last_finished: u64) {
    if !enabled() || !HAS_PENDING_SIGNALS.load(Ordering::Acquire) {
        return;
    }
    let done = now_us();
    let mut queue = SIGNAL_DONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut any_pending = false;
    for (sig, ts) in queue.iter_mut() {
        if *ts == 0 {
            if (*sig & SYNTHETIC_BIT) == 0 && *sig <= last_finished {
                *ts = done;
            } else {
                any_pending = true;
            }
        }
    }
    HAS_PENDING_SIGNALS.store(any_pending, Ordering::Release);
}

/// Rolling accumulation window for either DXGI flip or GPU completion endpoints.
#[derive(Clone, Debug, Default)]
pub(crate) struct Window {
    pub(crate) consumed: u64,
    sum: u64,
    last: u64,
    reports: u32,
    pictures: u32,
}

impl Window {
    /// Attributes newly consumed reports in `(self.consumed + 1)..=report` to `end`.
    /// Returns `Some((picture_mean_us, report_count))` if at least one report was charged.
    pub(crate) fn add(
        &mut self,
        report: u64,
        end: u64,
        motion: impl Fn(u64) -> u64,
    ) -> Option<(u32, u32)> {
        if report <= self.consumed {
            return None;
        }
        let before = self.consumed;
        self.consumed = report;
        if report - before > MAX_REPORT_GAP {
            return None;
        }
        let mut pic_sum = 0u64;
        let mut pic_reports = 0u32;
        for i in (before + 1)..=report {
            let arrival = motion(i);
            if arrival != 0 && end > arrival && end - arrival < MAX_SAMPLE_US {
                let dt = end - arrival;
                pic_sum += dt;
                pic_reports += 1;
            }
        }
        if pic_reports > 0 {
            self.sum += pic_sum;
            self.reports += pic_reports;
            self.last = end;
            self.pictures += 1;
            Some(((pic_sum / u64::from(pic_reports)) as u32, pic_reports))
        } else {
            None
        }
    }

    /// Consumes the current window and returns the mean latency in microseconds (`0` if sparse/stale).
    pub(crate) fn take(&mut self, now: u64) -> u32 {
        let us = if self.pictures >= 2
            && now.saturating_sub(self.last) < MAX_SAMPLE_US
            && self.reports > 0
        {
            (self.sum / u64::from(self.reports)) as u32
        } else {
            0
        };
        self.reports = 0;
        self.pictures = 0;
        self.sum = 0;
        us
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Pending {
    submitted: u64,
    signal: u64,
    game_report: u64,
    warp_report: u64,
    id: u32,
    gpu_done: bool,
}

/// Tracks in-flight presents and matches each to DXGI flip and GPU completion.
#[derive(Clone, Debug)]
pub(crate) struct Tracker {
    pending: [Pending; PENDING_SLOTS],
    next: usize,
    pub(crate) since: u64,
    flips: Window,
    gpu: Window,
}

impl Default for Tracker {
    fn default() -> Self {
        Self {
            pending: [Pending::default(); PENDING_SLOTS],
            next: 0,
            since: 0,
            flips: Window::default(),
            gpu: Window::default(),
        }
    }
}

impl Tracker {
    pub(crate) fn reset(&mut self, newest: u64, now: u64) {
        *self = Self::default();
        self.flips.consumed = newest;
        self.gpu.consumed = newest;
        self.since = now;
    }

    /// Records a presented picture together with its CPU submission time, GPU completion signal,
    /// consumed game report (`first` real frame), optional Frame Warp report, and DXGI present ID.
    pub(crate) fn record_present(
        &mut self,
        first: bool,
        game_report: u64,
        warp_report: u64,
        signal: u64,
        id: u32,
        submitted: u64,
    ) {
        if submitted != 0 && (signal != 0 || id != 0) {
            self.pending[self.next % PENDING_SLOTS] = Pending {
                submitted,
                signal,
                game_report: if first { game_report } else { 0 },
                warp_report,
                id,
                gpu_done: false,
            };
            self.next = self.next.wrapping_add(1);
        }
    }

    /// Processes completed DXGI flips and GPU submissions in chronological submission order.
    pub(crate) fn observe(
        &mut self,
        stats_present_count: u32,
        flip_us: u64,
        now: u64,
        completed: impl Fn(u64) -> u64,
        motion: impl Fn(u64) -> u64,
        mut on_picture: impl FnMut(bool, u32, u32),
    ) {
        for i in 0..PENDING_SLOTS {
            let slot = (self.next + i) % PENDING_SLOTS;
            let p = &mut self.pending[slot];
            if p.submitted == 0 || now.saturating_sub(p.submitted) >= MAX_SAMPLE_US {
                continue;
            }
            let matched = stats_present_count != 0
                && p.id == stats_present_count
                && flip_us >= p.submitted
                && flip_us <= now;
            let done = if p.gpu_done || p.signal == 0 {
                0
            } else {
                completed(p.signal)
            };
            let ready = done != 0 && done >= p.submitted && done <= now;
            if !matched && !ready {
                continue;
            }
            let through = if p.warp_report != 0 {
                p.warp_report
            } else {
                p.game_report
            };
            if matched {
                if let Some((pic_us, reports)) = self.flips.add(through, flip_us, &motion) {
                    on_picture(true, pic_us, reports);
                }
                p.id = 0;
            }
            if ready {
                if let Some((pic_us, reports)) = self.gpu.add(through, done, &motion) {
                    on_picture(false, pic_us, reports);
                }
                p.gpu_done = true;
            }
        }
    }

    /// Ends the current reporting window and returns display latency or GPU fallback.
    pub(crate) fn sample(&mut self, now: u64) -> Reading {
        self.since = now;
        let display = self.flips.take(now);
        let completion = self.gpu.take(now);
        Reading {
            us: if display != 0 { display } else { completion },
            flip: display != 0,
        }
    }
}

struct LiveState {
    tracker: Tracker,
    last_id: u32,
    last_log: u64,
    flip_samples: Vec<u32>,
    gpu_samples: Vec<u32>,
    flip_reports: u64,
    gpu_reports: u64,
}

impl LiveState {
    fn new(newest: u64, now: u64) -> Self {
        let mut tracker = Tracker::default();
        tracker.reset(newest, now);
        Self {
            tracker,
            last_id: 0,
            last_log: now,
            flip_samples: Vec::with_capacity(256),
            gpu_samples: Vec::with_capacity(256),
            flip_reports: 0,
            gpu_reports: 0,
        }
    }
}

static LIVE: Mutex<Option<LiveState>> = Mutex::new(None);
static RESET_FLAG: AtomicBool = AtomicBool::new(false);
static PUBLISHED_READING: AtomicU64 = AtomicU64::new(0);
static PUBLISHED_AT_US: AtomicU64 = AtomicU64::new(0);

/// Resets turn latency tracking (called on mode switches, menu/look locks, or swap chain resize).
pub(crate) fn reset() {
    if !enabled() {
        return;
    }
    RESET_FLAG.store(true, Ordering::Release);
    PUBLISHED_READING.store(0, Ordering::Release);
    PUBLISHED_AT_US.store(0, Ordering::Release);
}

/// Returns the latest turn latency reading for the F9 overlay, or `None` if unavailable/stale.
pub fn overlay_reading() -> Option<Reading> {
    if !enabled() {
        return None;
    }
    let reading = Reading::unpack(PUBLISHED_READING.load(Ordering::Acquire));
    if reading.us == 0 {
        return None;
    }
    let published_at = PUBLISHED_AT_US.load(Ordering::Acquire);
    if published_at == 0 || now_us().saturating_sub(published_at) >= 1_500_000 {
        return None;
    }
    Some(reading)
}

/// Computes `(mean_ms, median_ms, p95_ms)` from microsecond samples.
fn summarize_samples(samples: &mut [u32]) -> Option<(f64, f64, f64)> {
    if samples.len() < 2 {
        return None;
    }
    let sum: u64 = samples.iter().map(|&v| u64::from(v)).sum();
    let mean_ms = sum as f64 / samples.len() as f64 / 1000.0;
    samples.sort_unstable();
    let at = |share: f64| {
        let idx = ((samples.len() - 1) as f64 * share).round() as usize;
        f64::from(samples[idx]) / 1000.0
    };
    Some((mean_ms, at(0.5), at(0.95)))
}

/// Records one swap chain `Present` and polls DXGI frame statistics + GPU completions.
#[allow(clippy::too_many_arguments)]
pub(crate) fn on_present(
    swap_chain: &IDXGISwapChain3,
    present_ok: bool,
    first: bool,
    game_report: u64,
    warp_report: u64,
    submitted_us: u64,
    flown: u64,
    immediate_done_us: u64,
) {
    if !enabled() {
        return;
    }
    let now = now_us();
    let newest = NEWEST_REPORT.load(Ordering::Acquire);

    let signal = if flown != 0 {
        let done = if crate::host::finished() >= flown {
            now
        } else {
            0
        };
        register_signal(flown, done, true);
        flown
    } else if immediate_done_us != 0 {
        let sig = SYNTHETIC_SIGNAL.fetch_add(1, Ordering::Relaxed) | SYNTHETIC_BIT;
        register_signal(sig, immediate_done_us, false);
        sig
    } else {
        0
    };

    let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    let state = live.get_or_insert_with(|| LiveState::new(newest, now));
    if RESET_FLAG.swap(false, Ordering::AcqRel) {
        state.tracker.reset(newest, now);
        state.last_id = 0;
        state.last_log = now;
        state.flip_samples.clear();
        state.gpu_samples.clear();
        state.flip_reports = 0;
        state.gpu_reports = 0;
    }

    let mut id = 0u32;
    if present_ok {
        // SAFETY: plain DXGI swap chain query.
        if let Ok(count) = unsafe { swap_chain.GetLastPresentCount() }
            && count != 0
            && count != state.last_id
        {
            id = count;
            state.last_id = count;
        }
    }

    let mut stats = DXGI_FRAME_STATISTICS::default();
    let mut flip_us = 0u64;
    // SAFETY: plain DXGI frame statistics query into stack struct.
    if unsafe { swap_chain.GetFrameStatistics(&mut stats) }.is_ok()
        && stats.PresentCount != 0
        && stats.PresentRefreshCount == stats.SyncRefreshCount
        && stats.SyncQPCTime > 0
    {
        flip_us = qpc_to_us(stats.SyncQPCTime);
    }

    state
        .tracker
        .record_present(first, game_report, warp_report, signal, id, submitted_us);
    state.tracker.observe(
        stats.PresentCount,
        flip_us,
        now,
        completed_signal,
        |report| motion_arrival(newest, report),
        |is_flip, pic_us, reports| {
            if is_flip {
                if state.flip_samples.len() < MAX_LOG_SAMPLES {
                    state.flip_samples.push(pic_us);
                }
                state.flip_reports += u64::from(reports);
            } else {
                if state.gpu_samples.len() < MAX_LOG_SAMPLES {
                    state.gpu_samples.push(pic_us);
                }
                state.gpu_reports += u64::from(reports);
            }
        },
    );

    if now.saturating_sub(state.tracker.since) >= WINDOW_US {
        let reading = state.tracker.sample(now);
        if reading.us != 0 {
            PUBLISHED_READING.store(reading.pack(), Ordering::Release);
            PUBLISHED_AT_US.store(now, Ordering::Release);
        } else {
            PUBLISHED_READING.store(0, Ordering::Release);
            PUBLISHED_AT_US.store(0, Ordering::Release);
        }
    }

    if now.saturating_sub(state.last_log) >= LOG_US {
        state.last_log = now;
        let flip_summary = summarize_samples(&mut state.flip_samples);
        let gpu_summary = summarize_samples(&mut state.gpu_samples);
        if let Some((mean_ms, median_ms, p95_ms)) = flip_summary {
            tracing::info!(
                source = "display",
                frame_warp = crate::framewarp::active(),
                pictures = state.flip_samples.len(),
                reports = state.flip_reports,
                mean_ms = format_args!("{mean_ms:.1}"),
                median_ms = format_args!("{median_ms:.1}"),
                p95_ms = format_args!("{p95_ms:.1}"),
                "turn latency: mouse report to display"
            );
        } else if let Some((mean_ms, median_ms, p95_ms)) = gpu_summary {
            tracing::info!(
                source = "gpu",
                frame_warp = crate::framewarp::active(),
                pictures = state.gpu_samples.len(),
                reports = state.gpu_reports,
                mean_ms = format_args!("{mean_ms:.1}"),
                median_ms = format_args!("{median_ms:.1}"),
                p95_ms = format_args!("{p95_ms:.1}"),
                "turn to GPU: mouse report to GPU completion"
            );
        }
        state.flip_samples.clear();
        state.gpu_samples.clear();
        state.flip_reports = 0;
        state.gpu_reports = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turn_latency_includes_applied_delay_once_for_gpu_and_refresh_estimates() {
        let mut t = Tracker::default();
        for flip in [false, true] {
            for delay in [0u64, 12_000] {
                t.reset(0, 100);
                for n in 1u64..=3 {
                    let now = n * 20_000 + delay + 5_000;
                    t.record_present(true, n, 0, n, n as u32, now - 4_000);
                    t.observe(
                        n as u32,
                        if flip { now - 1_000 } else { 0 },
                        now,
                        |sig| sig * 20_000 + delay + 2_000,
                        |report| report * 20_000,
                        |_, _, _| {},
                    );
                }
                let r = t.sample(100_000);
                assert_eq!(r.us, (if flip { 4_000 } else { 2_000 } + delay) as u32);
                assert_eq!(r.flip, flip);
                assert_eq!(t.sample(600_000).us, 0);
            }
        }
    }

    #[test]
    fn warp_override_and_rewind_never_double_charge_reports() {
        let mut t = Tracker::default();
        t.reset(0, 100);
        // Frame 1: game consumed report 1, Frame Warp upgraded it to report 3.
        t.record_present(true, 1, 3, 1, 1, 10_000);
        t.observe(1, 12_000, 15_000, |_| 11_000, |r| r * 2_000, |_, _, _| {});
        // Frame 2: warp rewinds to older report 2 (must not re-charge 2 or 3).
        t.record_present(true, 2, 2, 2, 2, 20_000);
        t.observe(2, 22_000, 25_000, |_| 21_000, |r| r * 2_000, |_, _, _| {});
        // Frame 3: game consumed report 4 without warp (`warp_report == 0`).
        t.record_present(true, 4, 0, 3, 3, 30_000);
        t.observe(3, 32_000, 35_000, |_| 31_000, |r| r * 2_000, |_, _, _| {});

        let r = t.sample(40_000);
        // Reports 1, 2, 3 charged at flip 12_000: (10_000 + 8_000 + 6_000) = 24_000.
        // Report 4 charged at flip 32_000: 32_000 - 8_000 = 24_000.
        // Mean across 4 reports = 48_000 / 4 = 12_000 us.
        assert_eq!(
            r,
            Reading {
                us: 12_000,
                flip: true
            }
        );
    }

    #[test]
    fn falls_back_to_gpu_completion_when_dxgi_refresh_is_missing_or_mismatched() {
        let mut t = Tracker::default();
        t.reset(0, 100);
        for n in 1u64..=3 {
            let submitted = n * 20_000;
            t.record_present(true, n, 0, n, n as u32, submitted);
            // flip_us before submitted (mismatch) or 0 -> ignored by flips window, accepted by GPU window.
            t.observe(
                n as u32,
                submitted - 500,
                submitted + 5_000,
                |sig| sig * 20_000 + 2_500,
                |report| report * 20_000 - 1_000,
                |_, _, _| {},
            );
        }
        let r = t.sample(100_000);
        assert_eq!(
            r,
            Reading {
                us: 3_500,
                flip: false
            }
        );

        // Once DXGI refresh matches later frames, display latency takes precedence.
        for n in 4u64..=5 {
            let submitted = n * 20_000;
            t.record_present(true, n, 0, n, n as u32, submitted);
            t.observe(
                n as u32,
                submitted + 4_000,
                submitted + 5_000,
                |sig| sig * 20_000 + 2_500,
                |report| report * 20_000 - 1_000,
                |_, _, _| {},
            );
        }
        let r = t.sample(120_000);
        // Once DXGI flips match, `flips` attributes reports 1..=4 at frame 4 (84_000) and report 5 at frame 5 (104_000):
        // ((65_000 + 45_000 + 25_000 + 5_000) + 5_000) / 5 = 29_000 us.
        assert_eq!(
            r,
            Reading {
                us: 29_000,
                flip: true
            }
        );
    }

    #[test]
    fn generated_pictures_charge_warp_reports_without_charging_real_game_report_twice() {
        let mut t = Tracker::default();
        t.reset(0, 100);
        // Real frame 0: consumes report 1 (arrived 5_000, flip 8_000 -> 3_000).
        t.record_present(true, 1, 0, 1, 1, 6_000);
        t.observe(1, 8_000, 9_000, |_| 7_000, |r| r * 5_000, |_, _, _| {});
        // Generated frame without warp: `first = false`, `warp_report = 0` -> charges nothing.
        t.record_present(false, 1, 0, 2, 2, 10_000);
        t.observe(2, 12_000, 13_000, |_| 11_000, |r| r * 5_000, |_, _, _| {});
        // Generated frame with warp to report 2 -> charges report 2 once (arrived 10_000, flip 18_000 -> 8_000).
        t.record_present(false, 1, 2, 3, 3, 16_000);
        t.observe(3, 18_000, 19_000, |_| 17_000, |r| r * 5_000, |_, _, _| {});
        // Real frame (`first = true`) with game_report 1 (already below consumed 2) -> charges nothing.
        t.record_present(true, 1, 0, 4, 4, 22_000);
        t.observe(4, 24_000, 25_000, |_| 23_000, |r| r * 5_000, |_, _, _| {});
        // Next real frame (`first = true`, report 3 -> arrived 15_000, flip 30_000 -> 15_000).
        t.record_present(true, 3, 0, 5, 5, 28_000);
        t.observe(5, 30_000, 31_000, |_| 29_000, |r| r * 5_000, |_, _, _| {});

        let r = t.sample(35_000);
        // Mean across the 3 charged reports: (3_000 + 8_000 + 15_000) / 3 = 8_666 us.
        assert_eq!(
            r,
            Reading {
                us: 8_666,
                flip: true
            }
        );
    }

    #[test]
    fn rejects_excessive_gaps_stale_arrivals_and_single_picture_windows() {
        let mut w = Window::default();
        assert_eq!(w.add(2000, 10_000, |_| 5_000), None);
        assert_eq!(w.consumed, 2000);

        // Arrival older than MAX_SAMPLE_US (500 ms) is ignored.
        assert_eq!(w.add(2001, 600_000, |_| 50_000), None);
        // One valid picture is not enough (< 2 pictures).
        assert_eq!(w.add(2002, 600_000, |_| 590_000), Some((10_000, 1)));
        assert_eq!(w.take(610_000), 0);

        // Two valid pictures produce a reading, unless stale at take().
        assert_eq!(w.add(2003, 620_000, |_| 610_000), Some((10_000, 1)));
        assert_eq!(w.add(2004, 630_000, |_| 610_000), Some((20_000, 1)));
        assert_eq!(w.take(640_000), 15_000);
    }

    #[test]
    fn ring_wrap_preserves_submission_order() {
        let mut t = Tracker::default();
        t.reset(0, 100);
        // Push 36 frames through the 32-slot ring, observing the tail in batches.
        for n in 1u64..=36 {
            let sub = n * 10_000;
            t.record_present(true, n, 0, n, n as u32, sub);
            if n >= 5 {
                let oldest = n - 4;
                t.observe(
                    oldest as u32,
                    oldest * 10_000 + 3_000,
                    sub + 4_000,
                    |sig| sig * 10_000 + 2_000,
                    |r| r * 10_000,
                    |_, _, _| {},
                );
            }
        }
        let r = t.sample(365_000);
        assert_eq!(
            r,
            Reading {
                us: 3_000,
                flip: true
            }
        );
    }

    #[test]
    fn summarize_samples_computes_mean_median_and_p95() {
        assert_eq!(summarize_samples(&mut []), None);
        assert_eq!(summarize_samples(&mut [10_000]), None);
        let mut samples: Vec<u32> = (1..=21).map(|i| i * 1_000).collect();
        samples.reverse();
        let (mean, median, p95) = summarize_samples(&mut samples).unwrap();
        assert!((mean - 11.0).abs() < 1e-9);
        assert!((median - 11.0).abs() < 1e-9);
        assert!((p95 - 20.0).abs() < 1e-9);
    }
}
