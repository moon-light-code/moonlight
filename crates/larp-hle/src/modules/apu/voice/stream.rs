//! Per-edition PCM cache. The decoder owns the start of every line and can
//! only borrow the rest under a try-read guard. The disk worker is the sole
//! writer and owner of the eviction list, including any large retired buffers.
//! Copyright (C) 2026 the VIctory contributors. GPL-3.0-or-later.

use super::files;
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, RwLock,
        atomic::{
            AtomicBool, AtomicU8, AtomicU64,
            Ordering::{Acquire, Relaxed, Release},
        },
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};

#[cfg(test)]
mod tests;

const PCM_BYTES: usize = 128 << 20;
const MAX_READY: usize = 4096;
const QUEUE: usize = 64;
const PIN_MS: u64 = 1000;
const MAX_AGE: Duration = Duration::from_secs(2);
const EMPTY: u8 = 0;
const QUEUED: u8 = 1;
const READY: u8 = 2;
const INVALID: u8 = 3;

#[derive(Default)]
struct Counts {
    prefix_bytes: AtomicU64,
    pcm_bytes: AtomicU64,
    ready: AtomicU64,
    loads: AtomicU64,
    hits: AtomicU64,
    misses: AtomicU64,
    evicted: AtomicU64,
    busy: AtomicU64,
    dropped: AtomicU64,
    expired: AtomicU64,
    failed: AtomicU64,
    slow: AtomicU64,
    max_load_us: AtomicU64,
}

struct Requests {
    sender: SyncSender<Request>,
    counts: Arc<Counts>,
    clock: Instant,
}

struct Request {
    slot: Arc<Slot>,
    since: Instant,
}

struct Slot {
    key: Box<str>,
    len: usize,
    prefix: Box<[i16]>,
    prefix_ok: AtomicBool,
    counts: Arc<Counts>,
    state: AtomicU8,
    last_ms: AtomicU64,
    retry_ms: AtomicU64,
    pcm: RwLock<Option<Vec<i16>>>,
}

pub(super) struct Cache(Arc<Requests>);

pub(super) struct Clip {
    requests: Arc<Requests>,
    slot: Arc<Slot>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.counts
            .prefix_bytes
            .fetch_sub((self.prefix.len() * 2) as u64, Relaxed);
    }
}

impl Slot {
    fn verified_pcm(&self, dir: &Path) -> io::Result<Vec<i16>> {
        let data = files::take(dir, &self.key, self.len)?;
        files::check(data.starts_with(&self.prefix), "voice intro mismatch")?;
        Ok(data)
    }
}

impl Cache {
    pub(super) fn new(dir: &Path) -> io::Result<Self> {
        Self::start(dir, PCM_BYTES, PIN_MS)
    }

    fn channel() -> (Self, Receiver<Request>) {
        let (sender, rx) = mpsc::sync_channel(QUEUE);
        let cache = Self(Arc::new(Requests {
            sender,
            counts: Arc::default(),
            clock: Instant::now(),
        }));
        (cache, rx)
    }

    fn start(dir: &Path, budget: usize, pin_ms: u64) -> io::Result<Self> {
        let (cache, rx) = Self::channel();
        let mut worker = Worker {
            dir: dir.to_owned(),
            counts: Arc::clone(&cache.0.counts),
            budget,
            pin_ms,
            clock: cache.0.clock,
            used: 0,
            resident: Vec::new(),
        };
        // Slots never own senders. Retiring a book closes the channel even
        // when there are resident buffers. Never join a possibly stalled disk.
        std::thread::Builder::new()
            .name("voice-pcm".into())
            .spawn(move || {
                while let Ok(request) = rx.recv() {
                    if Arc::strong_count(&request.slot) > 1 {
                        worker.load(request);
                    }
                }
            })?;
        Ok(cache)
    }

    // The publisher supplies a verified prefix. No file-system calls here.
    pub(super) fn clip(&self, key: &str, samples: usize, prefix: &[i16]) -> io::Result<Arc<Clip>> {
        files::check(
            files::hex(key, 64)
                && (1..=files::MAX_SAMPLES).contains(&samples)
                && prefix.len() <= samples.min(super::binary::PREFIX),
            "bad streaming clip",
        )?;
        self.0
            .counts
            .prefix_bytes
            .fetch_add(std::mem::size_of_val(prefix) as u64, Relaxed);
        Ok(Arc::new(Clip {
            requests: Arc::clone(&self.0),
            slot: Arc::new(Slot {
                key: key.into(),
                len: samples,
                state: AtomicU8::new(EMPTY),
                prefix: prefix.into(),
                prefix_ok: AtomicBool::new(true),
                counts: Arc::clone(&self.0.counts),
                last_ms: AtomicU64::new(0),
                retry_ms: AtomicU64::new(0),
                pcm: RwLock::new(None),
            }),
        }))
    }

    pub(super) fn stats(&self) -> serde_json::Value {
        let c = &self.0.counts;
        serde_json::json!({
            "prefix_bytes": c.prefix_bytes.load(Relaxed),
            "pcm_bytes": c.pcm_bytes.load(Relaxed),
            "ready": c.ready.load(Relaxed),
            "loads": c.loads.load(Relaxed),
            "hits": c.hits.load(Relaxed),
            "misses": c.misses.load(Relaxed),
            "evictions": c.evicted.load(Relaxed),
            "budget_busy": c.busy.load(Relaxed),
            "queue_drops": c.dropped.load(Relaxed),
            "timeouts": c.expired.load(Relaxed),
            "load_failures": c.failed.load(Relaxed),
            "slow_loads": c.slow.load(Relaxed),
            "max_load_us": c.max_load_us.load(Relaxed),
        })
    }
}

impl Clip {
    // Publisher only. A fully resident edition no longer needs the slot.
    pub(super) fn load_pcm(&self, dir: &Path) -> io::Result<Vec<i16>> {
        self.slot.verified_pcm(dir)
    }

    pub(super) fn len(&self) -> usize {
        self.slot.len
    }

    pub(super) fn ready(&self) -> bool {
        self.len() == self.slot.prefix.len() || self.slot.state.load(Acquire) == READY
    }

    // A hint for a new nonzero seek only. The actual read still checks the
    // prefix or takes a nonblocking guard, since eviction can race this test.
    pub(super) fn can_start(&self, end: usize) -> bool {
        if end.min(self.len()) <= self.slot.prefix.len() {
            self.slot.prefix_ok.load(Acquire)
        } else {
            self.slot.state.load(Acquire) == READY
        }
    }

    pub(super) fn prefetch(&self) {
        let s = &self.slot;
        let since = Instant::now();
        let now = since.duration_since(self.requests.clock).as_millis() as u64;
        s.last_ms.fetch_max(now, Relaxed);
        if self.ready() {
            return;
        }
        let state = s.state.load(Acquire);
        if !matches!(state, EMPTY | INVALID)
            || now < s.retry_ms.load(Relaxed)
            || s.state
                .compare_exchange(state, QUEUED, Acquire, Relaxed)
                .is_err()
        {
            return;
        }
        if self
            .requests
            .sender
            .try_send(Request {
                slot: Arc::clone(s),
                since,
            })
            .is_err()
        {
            self.requests.counts.dropped.fetch_add(1, Relaxed);
            s.retry_ms.store(now + 10, Relaxed);
            s.state.store(state, Release);
        }
    }

    /// False leaves the caller's decoded original untouched. No partial
    /// packet is returned, even if a request straddles the resident prefix.
    pub(super) fn read(&self, offset: usize, n: usize, consume: impl FnOnce(&[i16])) -> bool {
        let Some(end) = offset.checked_add(n).filter(|&end| end <= self.len()) else {
            return false;
        };
        self.prefetch();
        let c = &self.requests.counts;
        if end <= self.slot.prefix.len() && self.slot.prefix_ok.load(Acquire) {
            consume(&self.slot.prefix[offset..end]);
        } else if let Ok(guard) = self.slot.pcm.try_read()
            && let Some(data) = guard.as_ref()
        {
            consume(&data[offset..end]);
        } else {
            c.misses.fetch_add(1, Relaxed);
            return false;
        }
        c.hits.fetch_add(1, Relaxed);
        true
    }
}

struct Worker {
    dir: PathBuf,
    counts: Arc<Counts>,
    clock: Instant,
    budget: usize,
    pin_ms: u64,
    used: usize,
    resident: Vec<Arc<Slot>>,
}

impl Worker {
    fn now(&self) -> u64 {
        self.clock.elapsed().as_millis() as u64
    }

    fn account(&self) {
        self.counts.ready.store(self.resident.len() as u64, Relaxed);
        self.counts.pcm_bytes.store(self.used as u64, Relaxed);
    }

    fn reserve(&mut self, bytes: usize) -> bool {
        if bytes > self.budget {
            return false;
        }
        while self.used > self.budget - bytes || self.resident.len() >= MAX_READY {
            let now = self.now();
            let idle = |slot: &Slot| now.saturating_sub(slot.last_ms.load(Relaxed)) >= self.pin_ms;
            let Some((i, old)) = self
                .resident
                .iter()
                .enumerate()
                .filter(|(_, s)| idle(s))
                .min_by_key(|(_, s)| s.last_ms.load(Relaxed))
            else {
                return false;
            };
            let Ok(mut guard) = old.pcm.try_write() else {
                return false;
            };
            if !idle(old) {
                return false;
            }
            let data = guard.take();
            self.used -= old.len * 2;
            drop(guard);
            old.state.store(EMPTY, Release);
            self.resident.swap_remove(i);
            drop(data);
            self.counts.evicted.fetch_add(1, Relaxed);
            self.account();
        }
        true
    }

    fn load(&mut self, request: Request) {
        let Request { slot, since } = request;
        if since.elapsed() >= MAX_AGE {
            self.counts.expired.fetch_add(1, Relaxed);
            slot.state.store(EMPTY, Release);
            return;
        }
        if !self.reserve(slot.len * 2) {
            self.counts.busy.fetch_add(1, Relaxed);
            slot.retry_ms.store(self.now() + 50, Relaxed);
            slot.state.store(EMPTY, Release);
            return;
        }
        let result = slot.verified_pcm(&self.dir);
        let elapsed = since.elapsed();
        self.counts
            .max_load_us
            .fetch_max(elapsed.as_micros() as u64, Relaxed);
        if elapsed > Duration::from_millis(80) {
            self.counts.slow.fetch_add(1, Relaxed);
        }
        let Ok(data) = result else {
            slot.prefix_ok.store(false, Release);
            slot.retry_ms.store(self.now() + 5000, Relaxed);
            slot.state.store(INVALID, Release);
            self.counts.failed.fetch_add(1, Relaxed);
            return;
        };
        let mut guard = slot.pcm.write().unwrap_or_else(|e| e.into_inner());
        *guard = Some(data);
        drop(guard);
        self.used += slot.len * 2;
        self.resident.push(Arc::clone(&slot));
        self.counts.loads.fetch_add(1, Relaxed);
        self.account();
        slot.prefix_ok.store(true, Release);
        slot.state.store(READY, Release);
    }
}
