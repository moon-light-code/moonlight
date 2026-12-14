//! Synthetic collisions, publication, event delivery and log rotation.
//! Copyright (C) 2026 the VIctory contributors. GPL-3.0-or-later.
use super::*;
use std::sync::mpsc;

mod detection;
mod runtime;
mod seeks;

#[test]
fn standalone_follows_a_shortened_opus_pause_only_on_an_identified_cursor() {
    let pause = &[0xf8, 0xff, 0xfe];
    let mut take = line(1, &[1, 2, 0, 0, 0, 0, 0, 3, 4], 0);
    for (i, p) in take.packets.iter_mut().enumerate() {
        p.frames = 960;
        if (2..7).contains(&i) {
            p.hash = *blake3::hash(pause).as_bytes();
        }
    }
    take.end = take.packets.len() * 960;
    take.skip = 312;
    take.samples = Some((0..(take.end - take.skip) as i16).collect());
    let (b, rx) = bridge(vec![take]);
    let mut c = Cursor::default();
    let play = |c: &mut Cursor, bytes: &[u8]| {
        let mut out = [-1.; 960];
        c.receive(&b, bytes, &mut out);
        out
    };
    for bytes in [&[1; 32][..], &[2; 32], pause, pause, pause] {
        play(&mut c, bytes);
    }
    assert_eq!(play(&mut c, &[3; 32])[0], (7. * 960. - 312.) / 32768.);
    assert_eq!(play(&mut c, &[4; 32])[959], (9. * 960. - 313.) / 32768.);
    let edition = b.book.read().unwrap();
    assert_eq!(edition.active.0[0].stats.skipped.load(Relaxed), 2 * 960);
    drop(edition);
    assert_eq!(rx.try_iter().count(), 1);
    for bytes in [pause.as_slice(), pause, pause, &[3; 32], &[4; 32]] {
        assert_eq!(play(&mut c, bytes), [-1.; 960]);
    }
    for bytes in [&[1; 32][..], &[2; 32], pause, pause, pause] {
        play(&mut c, bytes);
    }
    assert_eq!(play(&mut c, &[4; 32]), [-1.; 960]); // not the next distinct packet
    for bytes in [&[1; 32][..], &[2; 32], pause, pause, pause] {
        play(&mut c, bytes);
    }
    c.reset();
    assert_eq!(play(&mut c, &[3; 32]), [-1.; 960]);
    assert_eq!(play(&mut c, &[4; 32])[959], (9. * 960. - 313.) / 32768.);
    c.reset();
    assert_eq!(play(&mut c, &[3; 32]), [-1.; 960]);
    assert_eq!(play(&mut c, &[4; 32]), [-1.; 960]);
}

#[test]
#[ignore = "Reads a real Voice Studio edition from VICTORY_REVIEW_LIVE without publishing or playing"]
fn validate_published_audio() {
    let dir = std::path::PathBuf::from(std::env::var_os("VICTORY_REVIEW_LIVE").unwrap());
    assert!(dir.is_absolute());
    let start = std::time::Instant::now();
    let book = files::load(&dir).unwrap();
    let tracks = book.0.iter().filter_map(|line| {
        line.samples
            .as_ref()
            .map(|s| s.len())
            .or_else(|| line.clip.as_ref().map(|c| c.len()))
    });
    let samples: usize = tracks.clone().sum();
    let duplicates = book
        .0
        .windows(2)
        .filter(|p| p[0].packets == p[1].packets)
        .count();
    println!(
        "routes={} takes={} anchors={} samples={samples} duplicate_sequences={duplicates} elapsed={:?}",
        book.0.len(),
        tracks.count(),
        book.1.len(),
        start.elapsed()
    );
    assert!(samples > 0);
}

#[test]
fn busy_catalogue_and_full_event_queue_do_not_block_or_mix_wrong_audio() {
    let (b, rx) = bridge(vec![line(b'a', &[1, 2, 3], 8192)]);
    let mut c = Cursor::default();
    {
        let _publishing = b.book.write().unwrap();
        assert_eq!(send(&mut c, &b, 1), [0.; 120]);
    }
    assert_eq!(send(&mut c, &b, 2), [0.; 120]);
    assert!(rx.try_recv().is_err());
    for _ in 0..64 {
        assert!(
            b.events
                .as_ref()
                .unwrap()
                .try_send(Hit {
                    id: [b'f'; 24],
                    replaced: false
                })
                .is_ok()
        );
    }
    send(&mut c, &b, 1);
    {
        // The current take is pinned, so publication and a stalled event
        // consumer must not prevent playback on the decoder's thread.
        let _publishing = b.book.write().unwrap();
        assert_eq!(send(&mut c, &b, 2)[96..], [0.25; 24]);
    }
    let mut stereo = [0.75; 240];
    c.apply(&b, &[0xfc; 32], &mut stereo, 2);
    assert_eq!(stereo, [0.75; 240]);
    assert_eq!(send(&mut c, &b, 3), [0.; 120]);
    assert_eq!(rx.try_iter().count(), 64);
}

#[test]
fn large_playback_bursts_fit_the_studio_protocol() {
    let tmp = tempfile::tempdir().unwrap();
    let lines = (0..1000).map(|i| {
        let mut entry = line(b'a', &[1, 2], 0);
        entry.id.copy_from_slice(format!("{i:024x}").as_bytes());
        entry.stats.start(8_600_000, Some(8_599_040));
        entry.stats.samples.store(u64::MAX, Relaxed);
        entry.stats.position.store(8_640_000, Relaxed);
        entry.stats.missed_at.store(8_600_001, Relaxed);
        entry.stats.skipped.store(u64::MAX, Relaxed);
        entry
    });
    let (b, _) = bridge(lines.collect());
    files::report(tmp.path(), &b.book.read().unwrap()).unwrap();
    let log = std::fs::read_to_string(tmp.path().join("playback.jsonl")).unwrap();
    let mut total = 0;
    for row in log.split_inclusive('\n') {
        assert!(row.len() < 65536 && row.ends_with('\n'));
        let json: serde_json::Value = serde_json::from_str(row).unwrap();
        total += json["routes"].as_array().unwrap().len();
    }
    assert_eq!(total, 1000);
}

fn line(id: u8, sequence: &[u8], value: i16) -> Line {
    Line {
        clip: None,
        scene: false,
        stats: Stats::default(),
        id: [id; 24],
        skip: 30,
        end: sequence.len() * 120 - 30,
        packets: sequence
            .iter()
            .map(|n| Packet {
                hash: *blake3::hash(&[*n; 32]).as_bytes(),
                frames: 120,
            })
            .collect(),
        samples: Some(vec![value; sequence.len() * 120 - 60].into()),
    }
}

fn bridge(mut lines: Vec<Line>) -> (Bridge, mpsc::Receiver<Hit>) {
    lines.sort_by(|a, b| a.packets.cmp(&b.packets));
    let (events, rx) = mpsc::sync_channel(64);
    (
        Bridge {
            book: RwLock::new(Edition {
                active: Arc::new(Book::new(lines)),
                ..Edition::default()
            }),
            events: Some(events),
            totals: Totals::default(),
        },
        rx,
    )
}

fn send(cursor: &mut Cursor, bridge: &Bridge, n: u8) -> [f32; 120] {
    let mut pcm = [0.; 120];
    cursor.receive(bridge, &[n; 32], &mut pcm);
    pcm
}

#[test]
fn disambiguating_only_in_encoder_padding_is_not_a_voice_start() {
    let mut a = line(1, &[1, 2, 3], 8192);
    let mut b = line(2, &[1, 2, 4], 16384);
    for route in [&mut a, &mut b] {
        route.scene = true;
        route.end = 240;
        route.samples = Some(vec![1; route.end - route.skip].into());
    }
    let (b, rx) = bridge(vec![a, b]);
    let mut cursor = Cursor::default();
    for token in [3, 1, 2, 3, 4] {
        assert_eq!(send(&mut cursor, &b, token), [0.; 120]);
    }
    assert!(rx.try_recv().is_err());
    for line in &b.book.read().unwrap().active.0 {
        assert_eq!(line.stats.starts.load(Relaxed), 0);
    }
}

#[test]
fn pause_edge_cannot_inject_one_dub_packet_into_unrelated_audio() {
    let mut scene = line(b'a', &[1, 2, 3, 3, 3, 4], 16384);
    scene.scene = true;
    for p in &mut scene.packets {
        p.frames = 960;
    }
    scene.samples = Some(vec![16384; 6 * 960 - 30].into());
    scene.end = 6 * 960;
    let (b, rx) = bridge(vec![scene]);
    let mut cursor = Cursor::default();
    let play = |cursor: &mut Cursor, n: u8| {
        let mut pcm = [-1.; 960];
        cursor.receive(&b, &[n; 32], &mut pcm);
        pcm
    };
    // The encoder's transition to a long DTX run can occur in an
    // unregistered line, even when it is unique within this edition.
    assert_eq!(play(&mut cursor, 2), [-1.; 960]);
    assert_eq!(play(&mut cursor, 9), [-1.; 960]);
    assert!(rx.try_recv().is_err());
    // A verified sequence still owns its transition. The first distinct
    // packet after the suppressed pause must return to the correct offset.
    assert_eq!(play(&mut cursor, 1)[30], 0.5);
    assert_eq!(play(&mut cursor, 2), [0.5; 960]);
    assert_eq!(play(&mut cursor, 4), [0.5; 960]);
    assert_eq!(rx.try_recv().unwrap().id, [b'a'; 24]);
    assert!(rx.try_recv().is_err());
}

#[test]
fn scene_resumes_on_unique_packets_and_leaves_ambiguous_audio_alone() {
    let mut scene = line(1, &[3, 4, 5, 6, 7, 8], 0);
    scene.scene = true;
    scene.samples = Some((0..660).collect());
    let (b, rx) = bridge(vec![scene, line(2, &[9, 6, 10], -1)]);
    let mut c = Cursor::default();
    assert_eq!(send(&mut c, &b, 6), [0.; 120]);
    let mut dual = [1.; 240];
    c.receive_channels(&b, &[5; 32], &mut dual, 2);
    for (i, pair) in dual.chunks_exact(2).enumerate() {
        assert_eq!(pair, [(210 + i) as f32 / 32768.; 2]);
    }
    c.reset();
    assert_eq!(send(&mut c, &b, 7)[0], 450. / 32768.);
    assert_eq!(rx.try_iter().count(), 1);
    let dir = tempfile::tempdir().unwrap();
    files::report(dir.path(), &b.book.read().unwrap()).unwrap();
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("playback.jsonl")).unwrap()).unwrap();
    assert_eq!(report["routes"][0]["dub_frames"], 240);
    assert_eq!(report["routes"][0]["starts"], 2);
}

#[test]
fn ambiguity_seek_reset_and_interleaving() {
    let (b, rx) = bridge(vec![
        line(1, &[1, 2, 3, 4], 16384),
        line(2, &[1, 2, 4, 5], -16384),
    ]);
    let mut a = Cursor::default();
    let mut c = Cursor::default();
    for n in [1, 2] {
        assert_eq!(send(&mut a, &b, n), [0.; 120]);
        assert_eq!(send(&mut c, &b, n), [0.; 120]);
    }
    assert!(rx.try_recv().is_err());
    let mix = send(&mut c, &b, 4);
    assert_eq!((mix[0], mix[48], mix[96]), (0., -0.25, -0.5));
    assert_eq!(send(&mut a, &b, 3)[96..], [0.5; 24]);
    assert_eq!(rx.try_recv().unwrap().id, [2; 24]);
    assert_eq!(rx.try_recv().unwrap().id, [1; 24]);
    assert_eq!(send(&mut a, &b, 7), [0.; 120]);
    assert_eq!(send(&mut a, &b, 4), [0.; 120]);
    c.reset();
    assert_eq!(send(&mut c, &b, 5), [0.; 120]);
}

#[test]
fn publication_applies_only_to_next_line_and_preserves_tail() {
    let (b, rx) = bridge(vec![line(1, &[1, 2, 3], 8192)]);
    let mut c = Cursor::default();
    send(&mut c, &b, 1);
    b.book.write().unwrap().active = Arc::new(Book::new(vec![line(1, &[1, 2, 3], -8192)]));
    assert_eq!(send(&mut c, &b, 2)[96..], [0.25; 24]);
    let tail = send(&mut c, &b, 3);
    assert_eq!(tail[..90], [0.25; 90]);
    assert_eq!(tail[90..], [0.; 30]);
    send(&mut c, &b, 1);
    assert_eq!(send(&mut c, &b, 2)[96..], [-0.25; 24]);
    assert_eq!(rx.try_iter().count(), 2);
}

#[test]
fn invalid_pcm_and_paths_cannot_be_published() {
    let dir = tempfile::tempdir().unwrap();
    let packets = vec![serde_json::json!({"frames":120,"hash":"1".repeat(64)}); 2];
    let mut value = serde_json::json!({"version":1,"entries":[{"id":"a".repeat(24),"skip":30,"samples":205,"packets":packets}]});
    let path = dir.path().join("current.json");
    std::fs::write(&path, value.to_string()).unwrap();
    assert!(files::load(dir.path()).is_ok());
    value["entries"][0]["standalone"] = true.into();
    std::fs::write(&path, value.to_string()).unwrap();
    assert!(files::load(dir.path()).is_err());
    value["entries"][0]["standalone"] = false.into();
    for name in ["../other".to_string(), "0".repeat(64)] {
        value["entries"][0]["take"] = name.into();
        std::fs::write(&path, value.to_string()).unwrap();
        assert!(files::load(dir.path()).is_err());
        assert!(files::preload(dir.path().to_owned(), false).is_err());
    }
}

#[test]
fn missing_log_only_tracks_unreplaced_playback_and_rotates() {
    use std::fs;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let path = dir.join("missing.jsonl");
    let old = dir.join("missing.1.jsonl");
    let mut hit = Hit {
        id: [b'a'; 24],
        replaced: true,
    };
    files::event(dir, hit, 1).unwrap();
    hit.replaced = false;
    assert!(!path.exists());
    files::event(dir, hit, 3).unwrap();
    let last: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("last.json")).unwrap()).unwrap();
    let first = fs::read_to_string(&path).unwrap();
    assert!(first.ends_with('\n'));
    let row: serde_json::Value = serde_json::from_str(&first).unwrap();
    assert_eq!(
        row,
        serde_json::json!({
            "id": "a".repeat(24), "seq": 3, "at_ms": last["at_ms"], "pid": std::process::id(),
            "session_ms": files::session_ms()
        })
    );
    files::event(dir, hit, 4).unwrap();
    let two = fs::read_to_string(&path).unwrap();
    assert!(two.starts_with(&first));
    assert_eq!(two.lines().count(), 2);
    // Pad the final JSON line with legal trailing whitespace to the exact cap.
    let archive = dir.join("missing-archive");
    for seq in 5..=7 {
        let mut segment = fs::read(&path).unwrap();
        assert_eq!(segment.pop(), Some(b'\n'));
        segment.resize(files::LOG_BYTES as usize - 1, b' ');
        segment.push(b'\n');
        fs::write(&path, segment).unwrap();
        files::event(dir, hit, seq).unwrap();
        assert_eq!(old.metadata().unwrap().len(), files::LOG_BYTES);
        let previous = fs::read_to_string(&old).unwrap();
        let tail: serde_json::Value =
            serde_json::from_str(previous.lines().next_back().unwrap()).unwrap();
        assert_eq!(tail["seq"], seq - 1);
        let current: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(current["seq"], seq);
        if seq == 6 {
            assert!(!archive.exists());
            fs::create_dir(&archive).unwrap();
            fs::write(archive.join("42-10.jsonl"), &first).unwrap();
        }
    }
    assert_eq!(fs::read_dir(&archive).unwrap().count(), 1);
    assert_eq!(
        fs::read_to_string(archive.join("42-10.jsonl")).unwrap(),
        first
    );
}
