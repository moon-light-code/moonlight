//! Read-only speech identification. A pair can enqueue a missing line,
//! never pick a replacement or change the decoder's output.
//! Copyright (C) 2026 the VIctory contributors. GPL-3.0-or-later.
use super::{
    Bridge, Edition, Hit, Line, Packet,
    files::{check, read},
};
use std::{collections::HashSet, io, path::Path};

pub(super) const FILE: &str = "global-v1.bin";
const HEADER: usize = 48;
const MAX_PAIRS: usize = 2_000_000;

fn prefix(bytes: &[u8]) -> u64 {
    u64::from_le_bytes(bytes[..8].try_into().unwrap())
}

// One bit test using the already computed BLAKE3. A set bit always
// requires an exact lookup, including packet duration for live takes.
#[derive(Default)]
struct Filter(Vec<u64>);

impl Filter {
    fn new(count: usize) -> Self {
        let words = count.div_ceil(4).next_power_of_two().min(1 << 17);
        Self(vec![0; words])
    }

    fn insert(&mut self, hash: u64) {
        let word = (hash >> 6) as usize & (self.0.len() - 1);
        self.0[word] |= 1 << (hash & 63);
    }

    fn contains(&self, hash: u64) -> bool {
        !self.0.is_empty()
            && self.0[(hash >> 6) as usize & (self.0.len() - 1)] & (1 << (hash & 63)) != 0
    }
}

#[derive(Default)]
pub(super) struct LiveFilter {
    starts: Filter,
    ids: HashSet<[u8; 24]>,
}

impl LiveFilter {
    pub(super) fn new<'a>(
        lines: &'a [Line],
        points: impl ExactSizeIterator<Item = &'a Packet>,
    ) -> Self {
        // A 1 MiB filter saturates with millions of scene anchors. Leave
        // the independent global journal filter at its original size.
        let words = (lines.len() + points.len())
            .div_ceil(4)
            .next_power_of_two()
            .min(1 << 22);
        let mut starts = Filter(vec![0; words]);
        for packet in points.chain(lines.iter().filter_map(|line| line.packets.first())) {
            starts.insert(prefix(&packet.hash));
        }
        Self {
            starts,
            ids: lines.iter().map(|line| line.id).collect(),
        }
    }

    pub(super) fn maybe(&self, packet: Packet) -> bool {
        self.starts.contains(prefix(&packet.hash))
    }
}

#[derive(Default)]
pub(super) struct Index {
    pub(super) lines: u32,
    pub(super) pairs: u32,
    bytes: Vec<u8>,
    filter: Filter,
    // Narrow the exact search to one bucket of the sorted file.
    offsets: Vec<u32>,
}

fn key(record: &[u8; 32]) -> (u64, u64) {
    (prefix(record), prefix(&record[8..]))
}

impl Index {
    pub(super) fn load(dir: &Path) -> io::Result<Self> {
        let bytes = read(&dir.join(FILE), (HEADER + MAX_PAIRS * 32) as u64)?;
        check(
            bytes.len() >= HEADER && &bytes[..8] == b"VSGLOB01",
            "global voice header",
        )?;
        let lines = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        let pairs = u32::from_le_bytes(bytes[12..16].try_into().unwrap());
        let body = &bytes[HEADER..];
        check(
            body.len() == pairs as usize * 32 && lines <= pairs && pairs <= lines * 4,
            "global voice counts",
        )?;
        check(
            blake3::hash(body).as_bytes() == &bytes[16..HEADER],
            "global voice checksum",
        )?;
        let mut filter = Filter::new(pairs as usize);
        let mut offsets = vec![0u32; (1 << 16) + 1];
        let mut ids = Vec::with_capacity(pairs as usize);
        let mut previous = None;
        for row in body.as_chunks::<32>().0 {
            let (a, b) = key(row);
            let pos = u32::from_le_bytes(row[28..].try_into().unwrap());
            check(
                previous < Some((a, b)) && a != b && pos != 0,
                "global voice pair order or position",
            )?;
            previous = Some((a, b));
            filter.insert(a.rotate_left(17) ^ b);
            offsets[(a >> 48) as usize + 1] += 1;
            ids.push(<[u8; 12]>::try_from(&row[16..28]).unwrap());
        }
        ids.sort_unstable();
        let mut count = 0u32;
        for group in ids.chunk_by(|a, b| a == b) {
            check(group.len() <= 4, "too many global pairs per line")?;
            count += 1;
        }
        check(lines == count, "global voice line count")?;
        for n in 1..offsets.len() {
            offsets[n] += offsets[n - 1];
        }
        Ok(Self {
            lines,
            pairs,
            bytes,
            filter,
            offsets,
        })
    }

    fn find(&self, a: u64, b: u64) -> Option<([u8; 12], u32)> {
        if a == b || !self.filter.contains(a.rotate_left(17) ^ b) {
            return None;
        }
        let bucket = (a >> 48) as usize;
        let start = self.offsets[bucket] as usize;
        let end = self.offsets[bucket + 1] as usize;
        let rows = &self.bytes[HEADER..].as_chunks::<32>().0[start..end];
        let row = &rows[rows.binary_search_by_key(&(a, b), key).ok()?];
        Some((
            row[16..28].try_into().unwrap(),
            u32::from_le_bytes(row[28..].try_into().unwrap()),
        ))
    }
}

#[derive(Default, Clone, Copy)]
pub(super) struct Detector {
    previous: Option<u64>,
    number: u32,
    last: Option<([u8; 12], u32)>,
}

impl Detector {
    pub(super) fn observe(
        &mut self,
        edition: &Edition,
        bridge: &Bridge,
        packet: Packet,
        size: usize,
    ) {
        let Some(events) = &bridge.events else { return };
        // Count even short packets between anchors to preserve line origin.
        self.number = self.number.wrapping_add(1);
        if size < 16 || packet.frames != 960 || edition.index.pairs == 0 {
            self.previous = None;
            return;
        }
        let b = prefix(&packet.hash);
        let Some(a) = self.previous.replace(b) else {
            return;
        };
        let Some((raw, position)) = edition.index.find(a, b) else {
            return;
        };
        // All anchors in a contiguous playback imply the same origin,
        // even for a seek into the middle. Replays imply a new origin.
        let occurrence = (raw, self.number.wrapping_sub(position));
        if self.last == Some(occurrence) {
            return;
        }
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut id = [0; 24];
        for (pair, byte) in id.chunks_exact_mut(2).zip(raw) {
            pair[0] = HEX[(byte >> 4) as usize];
            pair[1] = HEX[(byte & 15) as usize];
        }
        // Registered lines, including ones without a take, already emit
        // their own events. Do not mask a later anchor if the queue was full.
        if edition.active.2.ids.contains(&id)
            || events
                .try_send(Hit {
                    id,
                    replaced: false,
                })
                .is_ok()
        {
            self.last = Some(occurrence);
        }
    }
}
