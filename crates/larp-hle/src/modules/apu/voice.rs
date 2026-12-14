//! Optional local dubbing for mono Opus. Match a contiguous prefix of the actual packets,
//! pin that edition until the line ends, then let the next line pick up a
//! new take. Both Opus backends keep decoding even while playing a replacement:
//! a hole or a seek can therefore fall back to the original immediately.
//!
//! The worker sorts lines by packet sequence. Lines sharing a prefix are
//! contiguous, so two binary searches narrow the window without allocating.
//! Seekable stems also have an index of unambiguous full packet hashes.
//! No file, network, JSON, or blocking lock on the command path.
//!
//! Adapted from VIctory / Voice Studio, snapshot 42b1a37b.
//! Copyright (C) 2026 the VIctory contributors. GPL-3.0-or-later.

use std::{
    ops::Range,
    sync::{
        Arc, OnceLock, RwLock,
        atomic::{AtomicU64, Ordering::Relaxed},
        mpsc::SyncSender,
    },
};

mod anchors;
mod binary;
mod files;
mod global;
mod stream;
#[cfg(test)]
mod tests;

static LIVE: OnceLock<Arc<Bridge>> = OnceLock::new();

pub(super) fn prepare() -> std::io::Result<()> {
    let package = std::env::var_os("LARP_VOICE_DIR");
    let studio = package.is_none();
    let Some(dir) = package.or_else(|| std::env::var_os("VICTORY_VOICE_DIR")) else {
        return Ok(());
    };
    if LIVE.get().is_none() {
        // A distributed pack needs no writes. Existing Studio sessions use
        // the missing-line journal to build their translation queue.
        let logs = std::env::var_os("LARP_VOICE_LOGS").map_or(studio, |v| v == "1");
        let ready = files::preload(dir.into(), logs)?;
        LIVE.set(ready)
            .map_err(|_| std::io::Error::other("audio already active"))?;
    }
    Ok(())
}

pub(super) fn connect() -> Option<Arc<Bridge>> {
    LIVE.get().cloned()
}

pub(super) struct Bridge {
    book: RwLock<Edition>,
    events: Option<SyncSender<Hit>>,
    totals: Totals,
}

#[derive(Default)]
struct Totals {
    mono: AtomicU64,
    dual: AtomicU64,
    stereo: AtomicU64,
}

#[derive(Default)]
struct Edition {
    active: Arc<Book>,
    index: global::Index,
}

#[derive(Default)]
struct Book(
    Vec<Line>,
    anchors::Anchors,
    global::LiveFilter,
    Option<stream::Cache>,
);

#[derive(Clone, Copy)]
struct Point {
    line: usize,
    index: usize,
    offset: usize,
}

impl Book {
    fn new(mut lines: Vec<Line>) -> Self {
        lines.sort_unstable_by(|a, b| a.packets.cmp(&b.packets));
        let points = anchors::Anchors::new(&lines);
        let filter = global::LiveFilter::new(&lines, points.keys(&lines));
        Self(lines, points, filter, None)
    }
}

struct Line {
    scene: bool,
    stats: Stats,
    id: [u8; 24],
    packets: Vec<Packet>,
    skip: usize,
    // Exclusive end in decoder frames. Some routes carry whole padding
    // packets after the last sample, including routes without a take.
    end: usize,
    samples: Option<Arc<[i16]>>,
    clip: Option<Arc<stream::Clip>>,
}

impl Line {
    // The title can shorten a run of 20 ms Opus silence in ordinary speech.
    // Only skip more copies of the silent packet we have already played twice,
    // and only if the first different packet matches in full. This is not
    // a seek point: a new cursor still has to match the normal prefix.
    fn after_pause(&self, index: usize, next: Packet) -> Option<usize> {
        let pause = *self.packets.get(index)?;
        if pause.frames != 960
            || next.frames != 960
            || index < 2
            || self.packets[index - 2..index] != [pause; 2]
            || !anchors::silent(&pause)
        {
            return None;
        }
        // Bound the lookahead to 400 ms of missing silence.
        let gap = self.packets[index..]
            .iter()
            .take(21)
            .position(|p| *p != pause)?;
        (self.packets[index + gap] == next).then_some(gap)
    }
}

#[derive(Default)]
struct Stats {
    // A one-shot continuation across XApu cursor resets. Only a successful
    // replacement can arm it. It is local to the immutable edition and
    // independent of whether the optional journals are enabled.
    pause: AtomicU64,
    samples: AtomicU64,
    starts: AtomicU64,
    // Last start and optional earlier cold probe, both one-based PCM frames.
    // A validated line is at most 180 s at 48 kHz. Keep both in one update
    // even if two decoders start the same line concurrently.
    start_info: AtomicU64,
    position: AtomicU64,
    skipped: AtomicU64,
    // One based internally so a miss at the first sample is observable.
    missed_at: AtomicU64,
}

impl Stats {
    fn start(&self, frame: usize, probe: Option<usize>) -> bool {
        let cold = probe.map_or(0, |p| (p as u64 + 1) << 32);
        self.start_info.store(cold | (frame as u64 + 1), Relaxed);
        self.starts.fetch_add(1, Relaxed) == 0
    }
}

#[derive(Clone, Copy, PartialOrd, Ord, PartialEq, Eq, Hash)]
struct Packet {
    hash: [u8; 32],
    frames: usize,
}

#[derive(Clone, Copy)]
struct Hit {
    id: [u8; 24],
    replaced: bool,
}

#[derive(Default)]
pub(super) struct Cursor {
    book: Option<Arc<Book>>,
    candidates: Range<usize>,
    index: usize,
    offset: usize,
    identified: bool,
    fallback: bool,
    probe: Option<usize>,
    detector: global::Detector,
}

impl Cursor {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn apply(
        &mut self,
        bridge: &Bridge,
        bytes: &[u8],
        pcm: &mut [f32],
        channels: usize,
    ) {
        let counter = if channels == 1 {
            &bridge.totals.mono
        } else if bytes.first().is_some_and(|toc| toc & 4 == 0) {
            // A mono Opus packet may be decoded to two output channels.
            &bridge.totals.dual
        } else {
            if bridge.events.is_some() {
                bridge.totals.stereo.fetch_add(1, Relaxed);
            }
            self.reset();
            return;
        };
        if bridge.events.is_some() {
            counter.fetch_add(1, Relaxed);
        }
        self.receive_channels(bridge, bytes, pcm, channels);
    }

    #[cfg(test)]
    fn receive(&mut self, bridge: &Bridge, bytes: &[u8], pcm: &mut [f32]) {
        self.receive_channels(bridge, bytes, pcm, 1)
    }

    fn receive_channels(
        &mut self,
        bridge: &Bridge,
        bytes: &[u8],
        pcm: &mut [f32],
        channels: usize,
    ) {
        if bytes.is_empty() || pcm.is_empty() {
            self.reset();
            return;
        }
        let packet = Packet {
            hash: *blake3::hash(bytes).as_bytes(),
            frames: pcm.len() / channels,
        };
        // A reused decoder need not be reset between two adjacent lines.
        if self.book.is_some() {
            if self.advance(bridge, packet, bytes.len(), pcm) {
                if self.book.is_some() && !self.identified {
                    // A shared prefix is not yet a match. Keep following
                    // unregistered speech across these ambiguous packets.
                    if let Ok(current) = bridge.book.try_read() {
                        self.detector.observe(&current, bridge, packet, bytes.len());
                    } else {
                        self.detector = Default::default();
                    }
                }
                return;
            }
            *self = Self {
                detector: self.detector,
                ..Self::default()
            };
        }
        let Ok(edition) = bridge.book.try_read() else {
            self.detector = Default::default();
            return;
        };
        let current = &edition.active;
        self.detector.observe(&edition, bridge, packet, bytes.len());
        // Most packets belong to unrelated ambience. The bitmap covers
        // every live start and every scene anchor and may only overmatch.
        if !current.2.maybe(packet) {
            return;
        }
        // A page may start in the middle of a take, or follow a decoder
        // reset. Never align a new cursor by a DTX token or repeated hash.
        if let Some(p) = current
            .1
            .get(&packet, &current.0)
            .filter(|_| bytes.len() >= 16)
        {
            let line = &current.0[p.line];
            let next = p.offset + packet.frames;
            if !line.scene {
                let at = line.stats.pause.load(Relaxed);
                // Require a previously played prefix, a short forward jump
                // and two contiguous packets. Never use silence as a start.
                if at == 0
                    || p.offset < at as usize
                    || p.offset - at as usize > 20 * 960
                    || next >= line.end
                    || line
                        .stats
                        .pause
                        .compare_exchange(at, 0, Relaxed, Relaxed)
                        .is_err()
                {
                    return;
                }
                self.candidates = p.line..p.line + 1;
                self.index = p.index + 1;
                self.offset = next;
                self.book = Some(Arc::clone(current));
                return;
            }
            // A 20 ms transition into silence can occur in unlisted speech
            // even if its first packet is unique in this catalogue. A shared
            // second packet cannot confirm that entry. Check only fresh
            // mid-line seeks, before prefetching or playing a cached take.
            if p.index > 0
                && packet.frames == 960
                && let Some(following) = line.packets.get(p.index + 1)
                && following.frames == 960
                && current.1.get(following, &current.0).is_none()
            {
                return;
            }
            if p.index > 0
                && let Some(clip) = &line.clip
                && !clip.can_start(next.saturating_sub(line.skip))
            {
                // A cold seek starts past the resident intro. The current
                // packet cannot be replaced without waiting for disk. Use it
                // to prime the worker, then require a contiguous confirmation
                // before committing the language, counters or a missing hit.
                // Never do this for a line already playing on this cursor.
                if next >= line.end {
                    return;
                }
                clip.prefetch();
                self.probe = Some(p.offset.saturating_sub(line.skip));
                self.candidates = p.line..p.line + 1;
                self.index = p.index + 1;
                self.offset = next;
                self.book = Some(Arc::clone(current));
                return;
            }
            self.candidates = p.line..p.line + 1;
            self.index = p.index;
            self.offset = p.offset;
        } else {
            self.candidates = 0..current.0.len();
        }
        self.book = Some(Arc::clone(current));
        drop(edition);
        if !self.advance(bridge, packet, bytes.len(), pcm) {
            self.book = None;
            self.candidates = 0..0;
        }
    }

    fn advance(&mut self, bridge: &Bridge, packet: Packet, size: usize, pcm: &mut [f32]) -> bool {
        let Some(book) = &self.book else { return false };
        let start = self.candidates.start;
        let window = &book.0[self.candidates.clone()];
        let at = |l: &Line| l.packets.get(self.index).copied();
        let lower = window.partition_point(|l| at(l) < Some(packet));
        let end = window.partition_point(|l| at(l) <= Some(packet));
        if lower == end {
            // XApu can omit a run of silent packets. A unique forward
            // position in the same take is a continuation, not a new
            // language choice. Keep both the edition and any fallback.
            if !self.identified || size < 16 {
                return false;
            }
            let line = &window[0];
            let (index, offset) = if line.scene && book.2.maybe(packet) {
                let Some(point) = book.1.get(&packet, &book.0) else {
                    return false;
                };
                if point.line != start || point.index <= self.index {
                    return false;
                }
                (point.index, point.offset)
            } else if !line.scene
                && let Some(gap) = line.after_pause(self.index, packet)
            {
                (self.index + gap, self.offset + gap * 960)
            } else {
                return false;
            };
            if bridge.events.is_some() {
                let stats = &line.stats;
                stats
                    .skipped
                    .fetch_add((offset - self.offset) as u64, Relaxed);
                if line.scene {
                    stats.start(offset.saturating_sub(line.skip), None);
                }
            }
            self.index = index;
            self.offset = offset;
        } else {
            self.candidates = start + lower..start + end;
        }
        self.index += 1;
        let offset = self.offset;
        self.offset += packet.frames;
        if self.candidates.len() != 1 {
            return true;
        }

        let line = &book.0[self.candidates.start];
        if offset >= line.end {
            // A prefix can become unique only in the archive's padding.
            // There is no audible match, even for an in-memory take.
            self.reset();
            return true;
        }
        // A standalone line needs a prefix. A scene can restart at an exact anchor.
        let starting = !self.identified
            && (self.index >= 2 || (line.scene && book.1.get(&packet, &book.0).is_some()))
            && size >= 16
            && self.offset > line.skip;
        if !self.identified
            && !starting
            && let Some(clip) = &line.clip
        {
            // A standalone prefix often buys a whole extra packet of lead time.
            clip.prefetch();
        }
        if starting {
            self.detector = Default::default();
            self.identified = true;
        }
        let mut replaced = false;
        if self.identified && !self.fallback {
            // The archive's first sample is after Opus pre-skip. XApu's
            // first_frame/frame_count and channel layout are applied afterwards.
            let channels = pcm.len() / packet.frames;
            let dst = line.skip.saturating_sub(offset).min(packet.frames);
            let src = offset.saturating_sub(line.skip);
            let blend = starting && (!line.scene || self.probe.is_some());
            let mut play = |data: &[i16]| {
                let n = data.len();
                if bridge.events.is_some() {
                    line.stats.position.store((src + n) as u64, Relaxed);
                    line.stats.samples.fetch_add(n as u64, Relaxed);
                }
                // Blend into the replacement waveform over two milliseconds.
                for (i, (out, sample)) in pcm[dst * channels..]
                    .chunks_exact_mut(channels)
                    .zip(data)
                    .enumerate()
                {
                    let dub = f32::from(*sample) / 32768.;
                    if blend && i < 96 {
                        for s in out {
                            *s += (dub - *s) * (i as f32 / 96.);
                        }
                    } else {
                        out.fill(dub);
                    }
                }
            };
            if let Some(data) = &line.samples {
                let at = src.min(data.len());
                play(&data[at..(at + packet.frames - dst).min(data.len())]);
                replaced = true;
            } else if let Some(clip) = &line.clip
                && src < clip.len()
            {
                let n = (packet.frames - dst).min(clip.len() - src);
                replaced = clip.read(src, n, play);
                // Never resume the replacement halfway through a continuous line.
                self.fallback = !replaced;
                if self.fallback && bridge.events.is_some() {
                    line.stats.missed_at.store(src as u64 + 1, Relaxed);
                }
            }
        }
        if !line.scene && self.identified {
            if replaced
                && self.index >= 2
                && size == 3
                && anchors::silent(&packet)
                && line.packets[self.index - 2] == packet
            {
                line.stats.pause.store(self.offset as u64, Relaxed);
            } else if starting
                || (self.index >= 2 && anchors::silent(&line.packets[self.index - 2]))
            {
                line.stats.pause.store(0, Relaxed);
            }
        }
        if starting && let Some(events) = &bridge.events {
            let first = line
                .stats
                .start(offset.saturating_sub(line.skip), self.probe.take());
            if !line.scene || first {
                let _ = events.try_send(Hit {
                    id: line.id,
                    replaced,
                });
            }
        }
        if self.index == line.packets.len() {
            self.reset();
        }
        true
    }
}
