//! Seek points belong to an immutable, already sorted Book. Large catalogues
//! store packet coordinates instead of a second copy of every BLAKE3 hash.
//! The prefix only narrows the search. Every match checks the entire packet,
//! including its frame count, against the same edition's line data.
use super::{Line, Packet, Point};
use std::collections::HashMap;

#[cfg(test)]
mod tests;

const COMPACT_AT: usize = 1 << 16;
const BUCKETS: usize = 1 << 16;

// Validated manifests have at most 12,000 packets of <= 5,760 frames
// per line. All line indices and the total packet count also fit in u32.
const EXCLUDED: u32 = u32::MAX;

pub(super) fn silent(packet: &Packet) -> bool {
    static SILENCE: std::sync::LazyLock<[u8; 32]> =
        std::sync::LazyLock::new(|| *blake3::hash(&[0xf8, 0xff, 0xfe]).as_bytes());
    packet.frames == 960 && packet.hash == *SILENCE
}

fn indexed(line: &Line) -> bool {
    line.scene
        || line
            .packets
            .windows(2)
            .any(|p| p[0] == p[1] && silent(&p[0]))
}

#[derive(Default)]
pub(super) struct Anchors {
    small: HashMap<Packet, Point>,
    entries: Box<[Entry]>,
    buckets: Box<[u32]>,
}

#[derive(Clone, Copy)]
struct Entry {
    prefix: u32,
    line: u32,
    index: u32,
    offset: u32,
}

fn prefix(packet: &Packet) -> u32 {
    let [a, b, c, d, ..] = packet.hash;
    u32::from_le_bytes([a, b, c, d])
}

// Unrelated recordings can share the entire three-packet Opus transition
// into a suppressed pause. Padding past the playable extent can also match
// other recordings. Keep these packets for collision detection and sequential
// playback but not as entry points. Run only on the publisher thread.
fn seekable(line: &Line, index: usize, offset: usize) -> bool {
    if !line.scene {
        // A decoder page can begin a few packets after a suppressed pause.
        // These are continuation candidates only. A matching prefix must
        // already have played into this pause in the same edition.
        let before = &line.packets[index.saturating_sub(9)..index];
        if silent(&line.packets[index]) || !before.windows(2).any(|p| p[0] == p[1] && silent(&p[0]))
        {
            return false;
        }
    }
    offset < line.end
        && (index == 0
            || !line.packets[index + 1..]
                .windows(3)
                .take(3)
                .any(|w| w[0].frames >= 960 && w[0] == w[1] && w[1] == w[2]))
}

impl Entry {
    fn packet<'a>(&self, lines: &'a [Line]) -> &'a Packet {
        &lines[self.line as usize].packets[self.index as usize]
    }

    fn point(&self) -> Point {
        Point {
            line: self.line as usize,
            index: self.index as usize,
            offset: self.offset as usize,
        }
    }
}

impl Anchors {
    pub(super) fn new(lines: &[Line]) -> Self {
        let count = lines
            .iter()
            .filter(|l| indexed(l))
            .map(|l| l.packets.len())
            .sum::<usize>();
        if count < COMPACT_AT {
            Self::small(lines)
        } else {
            Self::compact(lines, count)
        }
    }

    fn small(lines: &[Line]) -> Self {
        let mut points = HashMap::new();
        for (line, entry) in lines.iter().enumerate().filter(|(_, l)| indexed(l)) {
            let mut offset = 0;
            for (index, &packet) in entry.packets.iter().enumerate() {
                points
                    .entry(packet)
                    .and_modify(|p: &mut Point| p.line = usize::MAX)
                    .or_insert(Point {
                        line,
                        index,
                        offset,
                    });
                offset += packet.frames;
            }
        }
        points.retain(|_, p| p.line != usize::MAX && seekable(&lines[p.line], p.index, p.offset));
        for entry in lines.iter().filter(|l| !indexed(l)) {
            for packet in &entry.packets {
                points.remove(packet);
            }
        }
        Self {
            small: points,
            ..Self::default()
        }
    }

    fn compact(lines: &[Line], count: usize) -> Self {
        let mut entries = Vec::with_capacity(count);
        for (line, entry) in lines.iter().enumerate().filter(|(_, l)| indexed(l)) {
            let mut offset = 0;
            for (index, packet) in entry.packets.iter().enumerate() {
                entries.push(Entry {
                    prefix: prefix(packet),
                    line: line as u32,
                    index: index as u32,
                    offset,
                });
                offset += packet.frames as u32;
            }
        }
        entries.sort_unstable_by(|a, b| {
            a.prefix
                .cmp(&b.prefix)
                .then_with(|| a.packet(lines).cmp(b.packet(lines)))
        });

        // A repeated token is not an anchor, even within just one scene.
        // Mark the kept entry too, so no member of a repeated run survives.
        entries.dedup_by(|later, first| {
            if later.prefix != first.prefix || later.packet(lines) != first.packet(lines) {
                return false;
            }
            first.offset = EXCLUDED;
            true
        });
        // A non-scene token can make an otherwise unique scene token
        // ambiguous. Keep the table sorted until all such lookups finish.
        for entry in lines.iter().filter(|l| !indexed(l)) {
            for packet in &entry.packets {
                if let Some(i) = find(&entries, prefix(packet), packet, lines) {
                    entries[i].offset = EXCLUDED;
                }
            }
        }
        entries.retain(|p| {
            p.offset != EXCLUDED
                && seekable(&lines[p.line as usize], p.index as usize, p.offset as usize)
        });
        let mut buckets = vec![0u32; BUCKETS + 1];
        for p in &entries {
            buckets[(p.prefix >> 16) as usize + 1] += 1;
        }
        for i in 1..buckets.len() {
            buckets[i] += buckets[i - 1];
        }
        Self {
            small: HashMap::new(),
            entries: entries.into_boxed_slice(),
            buckets: buckets.into_boxed_slice(),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.small.len() + self.entries.len()
    }

    // Only the publisher needs this iterator, once when building the filter.
    pub(super) fn keys<'a>(
        &'a self,
        lines: &'a [Line],
    ) -> Box<dyn ExactSizeIterator<Item = &'a Packet> + 'a> {
        if self.buckets.is_empty() {
            Box::new(self.small.keys())
        } else {
            Box::new(self.entries.iter().map(|p| p.packet(lines)))
        }
    }

    pub(super) fn get(&self, packet: &Packet, lines: &[Line]) -> Option<Point> {
        if self.buckets.is_empty() {
            return self.small.get(packet).copied();
        }
        let key = prefix(packet);
        let bucket = (key >> 16) as usize;
        let lo = self.buckets[bucket] as usize;
        let hi = self.buckets[bucket + 1] as usize;
        let entries = &self.entries[lo..hi];
        find(entries, key, packet, lines).map(|i| entries[i].point())
    }
}

fn find(entries: &[Entry], key: u32, packet: &Packet, lines: &[Line]) -> Option<usize> {
    entries
        .binary_search_by(|p| p.prefix.cmp(&key).then_with(|| p.packet(lines).cmp(packet)))
        .ok()
}
