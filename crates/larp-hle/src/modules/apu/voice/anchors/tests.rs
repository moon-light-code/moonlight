//! Differential tests against the original exact packet map and an optional
//! CPU-only lookup benchmark. These tests require no game or audio files.
use super::*;
use std::{
    mem::{size_of, size_of_val},
    time::Instant,
};

fn line(scene: bool, packets: Vec<Packet>) -> Line {
    Line {
        scene,
        stats: Default::default(),
        id: [b'a'; 24],
        end: packets.iter().map(|p| p.frames).sum(),
        packets,
        skip: 312,
        samples: None,
        clip: None,
    }
}

fn packet(i: usize) -> Packet {
    Packet {
        hash: *blake3::hash(&i.to_le_bytes()).as_bytes(),
        frames: 120 * ((i % 8) + 1),
    }
}

fn synthetic(n: usize) -> Vec<Line> {
    (0..n)
        .map(|i| line(true, (0..256).map(|p| packet(i * 256 + p)).collect()))
        .collect()
}

fn location(p: Option<Point>) -> Option<(usize, usize, usize)> {
    p.map(|p| (p.line, p.index, p.offset))
}

#[test]
fn shared_prefixes_durations_and_duplicate_runs() {
    let a = Packet {
        hash: [0; 32],
        frames: 120,
    };
    let b = Packet { frames: 240, ..a };
    let mut c = a;
    c.hash[31] = 45;
    let mut d = a;
    d.hash[31] = 46;
    let mut absent = a;
    absent.hash[30] = 1;
    let last = Packet {
        hash: [255; 32],
        frames: 960,
    };
    let lines = [
        line(true, vec![c, a, b, d, d, d, last]),
        line(true, vec![packet(4), packet(3)]),
        line(true, vec![packet(3)]),
        line(false, vec![a, packet(4)]),
    ];
    for index in [Anchors::new(&lines), Anchors::compact(&lines, 10)] {
        let get = |p: &Packet| location(index.get(p, &lines));
        assert_eq!(get(&c), Some((0, 0, 0)));
        assert_eq!(get(&b), Some((0, 2, 240)));
        assert_eq!(get(&last), Some((0, 6, 840)));
        for excluded in [a, d, packet(3), packet(4), absent, packet(999)] {
            assert_eq!(get(&excluded), None);
        }
        assert_eq!(index.len(), 3);
        assert_eq!(index.keys(&lines).len(), 3);
        for p in index.keys(&lines) {
            assert!(get(p).is_some());
        }
    }
}

#[test]
fn large_edition_matches_hash_map_and_filter() {
    let mut lines = synthetic(COMPACT_AT / 256);
    lines.push(line(
        false,
        (0..COMPACT_AT).step_by(7).map(packet).collect(),
    ));
    let compact = Anchors::new(&lines);
    let reference = Anchors::small(&lines);
    assert!(!compact.buckets.is_empty());
    assert_eq!(compact.len(), reference.len());
    assert_eq!(size_of::<Entry>(), 16);
    let filter = super::super::global::LiveFilter::new(&lines, compact.keys(&lines));
    for p in lines.iter().flat_map(|l| &l.packets) {
        let actual = location(compact.get(p, &lines));
        assert_eq!(actual, location(reference.get(p, &lines)));
        if actual.is_some() {
            assert!(filter.maybe(*p));
        }
    }
}

#[test]
fn pause_edge_is_unsafe_for_a_seek_but_does_not_remove_the_return_point() {
    let before = packet(1);
    let edge = packet(2);
    let quiet = packet(7);
    let after = packet(3);
    let lines = [line(true, vec![before, edge, quiet, quiet, quiet, after])];
    for index in [Anchors::small(&lines), Anchors::compact(&lines, 6)] {
        assert!(index.get(&edge, &lines).is_none());
        assert!(index.get(&before, &lines).is_some());
        assert!(index.get(&quiet, &lines).is_none());
        let resume = index.get(&after, &lines).unwrap();
        assert_eq!(resume.index, 5);
        assert_eq!(
            resume.offset,
            before.frames + edge.frames + 3 * quiet.frames
        );
        assert_eq!(index.keys(&lines).len(), 2);
    }
}

#[test]
fn all_three_transition_packets_and_pcm_padding_are_excluded_after_collision_checks() {
    let quiet = packet(7);
    let repeated = packet(14);
    let mut scene = line(
        true,
        vec![
            packet(1),
            packet(2),
            packet(3),
            packet(4),
            packet(5),
            quiet,
            quiet,
            quiet,
            packet(8),
            packet(9),
            repeated,
        ],
    );
    // The penultimate packet is the first fully outside the WAV.
    scene.end = scene.packets[..9].iter().map(|p| p.frames).sum::<usize>() - 1;
    let lines = [scene, line(true, vec![repeated, packet(15)])];
    for index in [Anchors::small(&lines), Anchors::compact(&lines, 13)] {
        for id in [3, 4, 5, 7, 9, 14] {
            assert!(index.get(&packet(id), &lines).is_none());
        }
        for id in [1, 2, 8, 15] {
            assert!(index.get(&packet(id), &lines).is_some());
        }
    }
}

#[test]
fn repeated_silence_never_becomes_a_seek_point() {
    let lines: Vec<_> = (0..8).map(|_| line(true, vec![packet(1); 8192])).collect();
    let index = Anchors::new(&lines);
    assert_eq!(index.len(), 0);
    assert_eq!(index.keys(&lines).len(), 0);
    assert!(index.get(&packet(1), &lines).is_none());
}

#[test]
#[ignore = "CPU and memory benchmark over 262144 synthetic Opus packet positions"]
fn benchmark_compact_anchors() {
    let count = 1 << 18;
    let lines = synthetic(count / 256);
    // Compare the same sequence of random-access hits and negative probes.
    let probes: Vec<_> = (0..count)
        .map(|i| packet((i * 65_537) % (2 * count)))
        .collect();
    for build in [Anchors::small, Anchors::new] {
        let start = Instant::now();
        let index = build(&lines);
        let build_time = start.elapsed();
        assert_eq!(index.len(), count);
        let bytes = index.small.capacity() * size_of::<(Packet, Point)>()
            + size_of_val(index.entries.as_ref())
            + size_of_val(index.buckets.as_ref());
        let start = Instant::now();
        let mut hits = 0;
        for p in &probes {
            if std::hint::black_box(index.get(p, &lines)).is_some() {
                hits += 1;
            }
        }
        let ns = start.elapsed().as_nanos() / count as u128;
        assert_eq!(hits, count / 2);
        // HashMap::capacity is a lower bound. It excludes spare slots and
        // hash table bookkeeping. Both payloads exclude shared line data.
        println!(
            "compact={} entries={count} payload_bytes_min={bytes} build={build_time:?} lookup_ns={ns} hits={hits}",
            !index.buckets.is_empty(),
        );
    }
}
