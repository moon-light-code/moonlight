//! Global catalogue coverage, generated from synthetic packet pairs.
//! Copyright (C) 2026 the VIctory contributors. GPL-3.0-or-later.
use super::*;
use std::{fs, path::Path};

fn hash(n: u8) -> u64 {
    u64::from_le_bytes(blake3::hash(&[n; 32]).as_bytes()[..8].try_into().unwrap())
}

fn table(dir: &Path, lines: u32, mut rows: Vec<(u64, u64, [u8; 12], u32)>) {
    rows.sort_unstable();
    let mut bytes = vec![0; 48];
    bytes[..8].copy_from_slice(b"VSGLOB01");
    bytes[8..12].copy_from_slice(&lines.to_le_bytes());
    bytes[12..16].copy_from_slice(&(rows.len() as u32).to_le_bytes());
    for (a, b, raw, position) in rows {
        bytes.extend(a.to_le_bytes());
        bytes.extend(b.to_le_bytes());
        bytes.extend(raw);
        bytes.extend(position.to_le_bytes());
    }
    let checksum = blake3::hash(&bytes[48..]);
    bytes[16..48].copy_from_slice(checksum.as_bytes());
    fs::write(dir.join(global::FILE), bytes).unwrap();
}

fn fixture(dir: &Path) {
    table(
        dir,
        2,
        vec![
            (hash(1), hash(2), [0xaa; 12], 1),
            (hash(3), hash(4), [0xaa; 12], 4),
            (hash(5), hash(6), [0xbb; 12], 7),
        ],
    );
}

#[test]
fn preflight_accepts_a_verified_global_index_without_any_live_takes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    assert!(files::preload(dir.to_owned(), true).is_err());
    fs::write(dir.join(global::FILE), b"bad index").unwrap();
    assert!(files::preload(dir.to_owned(), true).is_err());
    fixture(dir);
    assert!(files::preload(dir.to_owned(), false).is_err());
    let bridge = files::preload(dir.to_owned(), true).unwrap();
    let edition = bridge.book.read().unwrap();
    assert_eq!((edition.index.lines, edition.index.pairs), (2, 3));
    assert!(edition.active.0.is_empty());
}

fn observe(c: &mut Cursor, b: &Bridge, n: u8) {
    let mut pcm = [0.25; 960];
    c.receive(b, &[n; 32], &mut pcm);
    assert_eq!(pcm, [0.25; 960]);
}

#[test]
fn global_only_replay_seek_and_interleaving() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let (b, rx) = bridge(vec![]);
    b.book.write().unwrap().index = global::Index::load(dir.path()).unwrap();
    let mut c = Cursor::default();
    let mut d = Cursor::default();
    observe(&mut c, &b, 1);
    observe(&mut d, &b, 5);
    assert!(rx.try_recv().is_err());
    observe(&mut c, &b, 2);
    let first = rx.try_recv().unwrap();
    assert_eq!(first.id, [b'a'; 24]);
    assert!(!first.replaced);
    let mut dual = [0.25; 1920];
    d.receive_channels(&b, &[6; 32], &mut dual, 2);
    assert_eq!(dual, [0.25; 1920]);
    assert_eq!(rx.try_recv().unwrap().id, [b'b'; 24]);
    c.receive(&b, &[0; 2], &mut [0.; 960]);
    for n in [3, 4] {
        observe(&mut c, &b, n);
    }
    assert!(
        rx.try_recv().is_err(),
        "second anchor cannot repeat a start"
    );
    for n in [1, 2, 0, 3, 4, 5, 6] {
        observe(&mut c, &b, n);
    }
    assert_eq!(rx.try_recv().unwrap().id, [b'a'; 24]);
    assert_eq!(rx.try_recv().unwrap().id, [b'b'; 24]);
    assert!(rx.try_recv().is_err());
}

#[test]
fn discontinuities_do_not_make_pairs() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let (b, rx) = bridge(vec![]);
    b.book.write().unwrap().index = global::Index::load(dir.path()).unwrap();
    let mut c = Cursor::default();
    for case in 0..5 {
        observe(&mut c, &b, 1);
        match case {
            0 => c.reset(),
            1 => c.receive(&b, &[1; 15], &mut [0.; 960]),
            2 => c.receive(&b, &[1; 32], &mut [0.; 480]),
            3 => c.receive(&b, &[], &mut [0.; 960]),
            _ => {
                let _guard = b.book.write().unwrap();
                observe(&mut c, &b, 8);
            }
        }
        observe(&mut c, &b, 2);
        assert!(rx.try_recv().is_err());
    }
}

#[test]
fn registered_takes_take_precedence_and_report_coverage() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    for replaced in [true, false] {
        let mut live = line(b'a', &[1, 2, 7, 3, 4], 0);
        for packet in &mut live.packets {
            packet.frames = 960;
        }
        live.samples = replaced.then(|| vec![8192; 4800].into());
        live.end = 4800;
        let (b, rx) = bridge(vec![live]);
        b.book.write().unwrap().index = global::Index::load(dir.path()).unwrap();
        let mut c = Cursor::default();
        for n in [1, 2, 7, 3, 4] {
            let mut pcm = [0.; 960];
            c.receive(&b, &[n; 32], &mut pcm);
            assert_eq!(pcm[959], if n != 1 && replaced { 0.25 } else { 0. });
        }
        let hit = rx.try_recv().unwrap();
        assert_eq!(hit.id, [b'a'; 24]);
        assert_eq!(hit.replaced, replaced);
        assert!(rx.try_recv().is_err());
        files::report(dir.path(), &b.book.read().unwrap()).unwrap();
        for n in [3, 4] {
            observe(&mut c, &b, n);
        }
        assert!(rx.try_recv().is_err());
    }
    let rows = fs::read_to_string(dir.path().join("playback.jsonl")).unwrap();
    for row in rows.lines() {
        let json: serde_json::Value = serde_json::from_str(row).unwrap();
        assert_eq!(json["global_lines"], 2);
        assert_eq!(json["global_pairs"], 3);
    }
}

#[test]
fn global_integrity_and_pair_constraints() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let path = dir.join(global::FILE);
    fixture(dir);
    let mut bytes = fs::read(&path).unwrap();
    bytes[49] ^= 1;
    fs::write(&path, &bytes).unwrap();
    assert!(global::Index::load(dir).is_err());
    fs::write(&path, &bytes[..47]).unwrap();
    assert!(global::Index::load(dir).is_err());
    for (count, pairs) in [
        (1, vec![(1, 2, [0; 12], 0)]),
        (1, vec![(1, 1, [0; 12], 3)]),
        (2, vec![(1, 2, [0; 12], 1), (1, 2, [1; 12], 1)]),
        (2, vec![(1, 2, [0; 12], 1), (1, 3, [0; 12], 2)]),
        (1, (1..=5).map(|p| (0, u64::from(p), [0; 12], p)).collect()),
    ] {
        table(dir, count, pairs);
        assert!(global::Index::load(dir).is_err());
    }
}
