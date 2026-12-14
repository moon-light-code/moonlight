//! Synthetic canonical WAVs exercise the worker without a game or a studio.
//! Copyright (C) 2026 the VIctory contributors. GPL-3.0-or-later.

use super::*;
use std::{fs, hint::black_box, thread};

const N: usize = 4800;
const PREFIX: usize = 960;

fn wav(dir: &Path, sample: i16) -> String {
    let bytes = (N * 2) as u32;
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + bytes).to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend(48000u32.to_le_bytes());
    wav.extend(96000u32.to_le_bytes());
    wav.extend(b"\x02\0\x10\0data");
    wav.extend(bytes.to_le_bytes());
    wav.extend((0..N).flat_map(|_| sample.to_le_bytes()));
    let key = blake3::hash(&wav).to_hex().to_string();
    fs::create_dir_all(dir.join("takes")).unwrap();
    fs::write(dir.join("takes").join(format!("{key}.wav")), wav).unwrap();
    key
}

fn clip(cache: &Cache, dir: &Path, sample: i16) -> Arc<Clip> {
    cache.clip(&wav(dir, sample), N, &[sample; PREFIX]).unwrap()
}

fn until(mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < Duration::from_secs(5), "worker stalled");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn shared_pause_transition_cannot_confirm_an_unrelated_midpoint() {
    use super::super::{Book, Bridge, Cursor, Edition, Line, Packet};

    // Two different recordings can share the last two 20 ms packets before
    // a pause. Only the second of them is repeated inside the catalogue.
    let (cache, requests) = Cache::channel();
    let clip = cache.clip(&"0".repeat(64), N, &[16384; PREFIX]).unwrap();
    let line = Line {
        scene: true,
        stats: Default::default(),
        id: [b'a'; 24],
        packets: [1u8, 2, 3, 4, 3]
            .map(|n| Packet {
                hash: *blake3::hash(&[n; 32]).as_bytes(),
                frames: 960,
            })
            .into(),
        skip: 0,
        end: N,
        samples: None,
        clip: Some(Arc::clone(&clip)),
    };
    let (events, hits) = mpsc::sync_channel(4);
    let bridge = Bridge {
        book: RwLock::new(Edition {
            active: Arc::new(Book::new(vec![line])),
            ..Default::default()
        }),
        events: Some(events),
        totals: Default::default(),
    };
    let play = |cursor: &mut Cursor, n: u8| {
        let mut pcm = [-1.; 960];
        cursor.receive(&bridge, &[n; 32], &mut pcm);
        pcm
    };
    for ready in [false, true] {
        if ready {
            *clip.slot.pcm.write().unwrap() = Some(vec![16384; N]);
            clip.slot.state.store(READY, Release);
        }
        let mut cursor = Cursor::default();
        for n in [2, 3] {
            assert_eq!(play(&mut cursor, n), [-1.; 960]);
        }
        assert!(hits.try_recv().is_err());
        assert!(requests.try_recv().is_err());
    }
    // The same transition is valid once playback began at the real start.
    let mut cursor = Cursor::default();
    for n in [1, 2, 3] {
        assert_eq!(play(&mut cursor, n), [0.5; 960]);
    }
    assert!(hits.try_recv().unwrap().replaced);
}

#[test]
fn cold_tail_followed_by_a_forward_jump_cannot_restore_the_dub_mid_sentence() {
    use super::super::{Book, Bridge, Cursor, Edition, Line, Packet};

    let (cache, rx) = Cache::channel();
    let clip = cache.clip(&"0".repeat(64), N, &[16384; PREFIX]).unwrap();
    let line = Line {
        scene: true,
        stats: Default::default(),
        id: [b'a'; 24],
        packets: (1u8..=5)
            .map(|n| Packet {
                hash: *blake3::hash(&[n; 32]).as_bytes(),
                frames: 960,
            })
            .collect(),
        skip: 0,
        end: N,
        samples: None,
        clip: Some(Arc::clone(&clip)),
    };
    let bridge = Bridge {
        book: RwLock::new(Edition {
            active: Arc::new(Book::new(vec![line])),
            ..Default::default()
        }),
        events: Some(mpsc::sync_channel(4).0),
        totals: Default::default(),
    };
    let mut cursor = Cursor::default();
    let mut play = |n: u8| {
        let mut pcm = [-1.; 960];
        cursor.receive(&bridge, &[n; 32], &mut pcm);
        pcm[0]
    };
    assert_eq!(play(1), 0.5);
    assert_eq!(play(2), -1.);
    // Let the pending read complete while the title skips packet 3.
    let pending = rx.try_recv().unwrap();
    *pending.slot.pcm.write().unwrap() = Some(vec![16384; N]);
    pending.slot.state.store(READY, Release);
    assert_eq!(play(4), -1.);
    assert_eq!(play(5), -1.);
    let dir = tempfile::tempdir().unwrap();
    files::report(dir.path(), &bridge.book.read().unwrap()).unwrap();
    let log = fs::read_to_string(dir.path().join("playback.jsonl")).unwrap();
    let report: serde_json::Value = serde_json::from_str(&log).unwrap();
    let route = &report["routes"][0];
    assert_eq!(route["last_stream_miss_frame"], 960);
    assert_eq!(route["skipped_frames"], 960);
    assert_eq!(route["dub_frames"], 960);
    assert_eq!(play(1), 0.5);
    assert_eq!(play(2), 0.5);
    assert_eq!(cache.stats()["misses"], 1);
}

#[test]
fn cold_seek_is_provisional_and_never_undoes_a_confirmed_fallback() {
    use super::super::{Book, Bridge, Cursor, Edition, Line, Packet};

    for late in [false, true] {
        let (cache, rx) = Cache::channel();
        let clip = cache.clip(&"0".repeat(64), N, &[16384; PREFIX]).unwrap();
        let line = Line {
            scene: true,
            stats: Default::default(),
            id: [b'a'; 24],
            packets: (1u8..=5)
                .map(|n| Packet {
                    hash: *blake3::hash(&[n; 32]).as_bytes(),
                    frames: 960,
                })
                .collect(),
            skip: 0,
            end: N,
            samples: None,
            clip: Some(Arc::clone(&clip)),
        };
        let (events, hits) = mpsc::sync_channel(4);
        let bridge = Bridge {
            book: RwLock::new(Edition {
                active: Arc::new(Book::new(vec![line])),
                ..Default::default()
            }),
            events: Some(events),
            totals: Default::default(),
        };
        let mut cursor = Cursor::default();
        let mut play = |n: u8| {
            let mut pcm = [-1.; 1920];
            cursor.receive_channels(&bridge, &[n; 32], &mut pcm, 2);
            pcm
        };
        // A single, unconfirmed packet or the last playable packet must not
        // create a hit. The latter cannot buy any lead time for a cold clip.
        assert_eq!(play(5), [-1.; 1920]);
        assert!(rx.try_recv().is_err());
        assert_eq!(play(2), [-1.; 1920]);
        assert_eq!(play(9), [-1.; 1920]);
        assert!(hits.try_recv().is_err());
        assert_eq!(play(2), [-1.; 1920]);
        let pending = rx.try_recv().unwrap();
        assert!(rx.try_recv().is_err());
        let publish = || {
            *pending.slot.pcm.write().unwrap() = Some(vec![16384; N]);
            pending.slot.state.store(READY, Release);
        };
        if !late {
            publish();
        }
        let second = play(3);
        assert_eq!(hits.try_recv().unwrap().replaced, !late);
        if late {
            assert_eq!(second, [-1.; 1920]);
            publish();
        } else {
            assert_eq!(&second[..2], &[-1.; 2]);
            assert_eq!(&second[96..98], &[-0.25; 2]);
            assert!(second[192..].iter().all(|&x| x == 0.5));
        }
        let dir = tempfile::tempdir().unwrap();
        files::report(dir.path(), &bridge.book.read().unwrap()).unwrap();
        let log = fs::read(dir.path().join("playback.jsonl")).unwrap();
        let report: serde_json::Value = serde_json::from_slice(&log).unwrap();
        let route = &report["routes"][0];
        assert_eq!(route["last_cold_probe_frame"], 960);
        assert_eq!(route["last_start_frame"], 1920);
        assert_eq!(route["starts"], 1);
        assert_eq!(
            route["last_stream_miss_frame"].as_u64(),
            late.then_some(1920)
        );
        assert_eq!(play(5), [if late { -1. } else { 0.5 }; 1920]);
        // A subsequent seek with a resident clip can replace immediately.
        assert_eq!(play(2), [0.5; 1920]);
        assert_eq!(cache.stats()["misses"], u64::from(late));
    }
}

#[test]
fn cold_prefix_is_atomic_and_stalled_queue_is_bounded() {
    // A disconnected disk simulation: no thread ever services this channel.
    let (cache, rx) = Cache::channel();
    let key = "0".repeat(64);
    let line = cache.clip(&key, N, &[18; PREFIX]).unwrap();
    assert!(line.read(80, 120, |s| assert_eq!(s, [18; 120])));
    assert!(!line.read(PREFIX - 1, 120, |_| panic!("returned partial data")));
    assert!(!line.read(usize::MAX, 1, |_| panic!()));
    assert!(!line.read(N, 1, |_| panic!()));
    for _ in 0..100 {
        line.prefetch();
    }
    let first = rx.try_recv().unwrap();
    assert!(Arc::ptr_eq(&line.slot, &first.slot));
    assert!(rx.try_recv().is_err());
    for _ in 0..QUEUE {
        cache.clip(&key, N, &[]).unwrap().prefetch();
    }
    let last = cache.clip(&key, N, &[]).unwrap();
    assert!(!last.read(1, 1, |_| panic!()));
    assert_eq!(cache.stats()["queue_drops"], 1);
    assert_eq!(cache.stats()["misses"], 2);
    assert_eq!(rx.try_iter().count(), QUEUE);
    assert!(cache.clip("../invalid", N, &[]).is_err());
    assert!(cache.clip(&key, 1, &[1; 2]).is_err());
    assert!(cache.clip(&key, 0, &[]).is_err());
    assert!(cache.clip(&key, N, &[1; 3841]).is_err());
    assert!(cache.clip(&key, 1, &[1]).unwrap().ready());
}

#[test]
fn simultaneous_decoders_share_one_pending_request() {
    let (cache, rx) = Cache::channel();
    let line = cache.clip(&"a".repeat(64), N, &[15; PREFIX]).unwrap();
    let go = std::sync::Barrier::new(8);
    thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                go.wait();
                assert!(line.read(0, 120, |s| assert_eq!(s, [15; 120])));
                assert!(!line.read(PREFIX, 120, |_| panic!()));
            });
        }
    });
    assert_eq!(rx.try_iter().count(), 1);
    assert_eq!(cache.stats()["hits"], 8);
    assert_eq!(cache.stats()["misses"], 8);
}

#[test]
fn worker_loads_whole_clip_once_and_never_blocks_decoder() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::new(dir.path()).unwrap();
    let line = clip(&cache, dir.path(), -2400);
    line.prefetch();
    until(|| line.ready());
    assert!(line.read(PREFIX - 1, 2, |p| assert_eq!(p, [-2400, -2400])));
    assert!(line.read(N - 1, 1, |p| assert_eq!(p, [-2400])));
    {
        let _busy = line.slot.pcm.write().unwrap();
        assert!(!line.read(PREFIX, 1, |_| panic!("read a locked buffer")));
        assert!(line.read(0, 1, |p| assert_eq!(p, [-2400])));
    }
    let stats = cache.stats();
    assert_eq!(stats["loads"], 1);
    assert_eq!(stats["hits"], 3);
    assert_eq!(stats["misses"], 1);
    assert_eq!(stats["pcm_bytes"], N * 2);
    assert_eq!(stats["prefix_bytes"], PREFIX * 2);
    let retired = Arc::downgrade(&line.slot);
    drop(cache);
    assert!(line.read(N - 1, 1, |p| assert_eq!(p, [-2400])));
    drop(line);
    until(|| retired.upgrade().is_none());
}

#[test]
fn invalid_wave_headers_fail_even_with_correct_size_and_digest() {
    let dir = tempfile::tempdir().unwrap();
    let key = wav(dir.path(), 42);
    let takes = dir.path().join("takes");
    let bytes = fs::read(takes.join(format!("{key}.wav"))).unwrap();
    for i in [0, 4, 8, 12, 16, 20, 22, 24, 28, 32, 34, 36, 40] {
        let mut invalid = bytes.clone();
        invalid[i] ^= 1;
        let name = blake3::hash(&invalid).to_hex();
        fs::write(takes.join(format!("{name}.wav")), invalid).unwrap();
        assert!(files::take(dir.path(), &name, N).is_err(), "offset {i}");
    }
    for n in [0, N - 1, N + 1, usize::MAX] {
        assert!(files::take(dir.path(), &key, n).is_err());
    }
    assert_eq!(files::take(dir.path(), &key, N).unwrap(), vec![42; N]);
}

#[test]
fn corrupted_changed_missing_or_mismatched_takes_are_cold() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::new(dir.path()).unwrap();
    let missing = cache.clip(&"0".repeat(64), N, &[]).unwrap();
    let bad = clip(&cache, dir.path(), 44);
    let wrong = cache.clip(&wav(dir.path(), 88), N, &[89; PREFIX]).unwrap();
    let path = dir
        .path()
        .join("takes")
        .join(format!("{}.wav", bad.slot.key));
    let mut data = fs::read(&path).unwrap();
    data[44] ^= 1;
    fs::write(&path, &data).unwrap();
    for line in [&missing, &bad, &wrong] {
        line.prefetch();
    }
    until(|| cache.0.counts.failed.load(Relaxed) == 3);
    for line in [&missing, &bad, &wrong] {
        assert!(!line.ready());
        assert!(!line.read(0, 1, |_| panic!("invalid prefix")));
        assert!(!line.read(N - 1, 1, |_| panic!("wrong take")));
        assert_eq!(line.slot.state.load(Acquire), INVALID);
    }
    assert_eq!(cache.stats()["loads"], 0);
    assert_eq!(cache.stats()["pcm_bytes"], 0);
    // A fresh edition can load a repaired file before the old cooldown ends.
    data[44] ^= 1;
    fs::write(path, data).unwrap();
    let new = Cache::new(dir.path()).unwrap();
    let next = new.clip(&bad.slot.key, N, &[44; PREFIX]).unwrap();
    next.prefetch();
    until(|| next.ready());
    assert!(next.read(N - 1, 1, |p| assert_eq!(p, [44])));
    assert!(!bad.ready());
}

#[test]
fn cache_evicts_only_idle_pcm_and_preserves_prefixes() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::start(dir.path(), N * 2, 0).unwrap();
    let a = clip(&cache, dir.path(), 1);
    let b = clip(&cache, dir.path(), 2);
    for line in [&a, &b, &a] {
        line.prefetch();
        until(|| line.ready());
        assert_eq!(cache.stats()["pcm_bytes"], N * 2);
    }
    assert_eq!(cache.stats()["evictions"], 2);
    assert_eq!(cache.stats()["ready"], 1);
    assert!(!b.ready());
    assert!(b.read(0, 1, |s| assert_eq!(s, [2])));
}

#[test]
fn recent_audio_is_pinned_and_expired_requests_skip_io() {
    let dir = tempfile::tempdir().unwrap();
    let (cache, rx) = Cache::channel();
    let a = clip(&cache, dir.path(), 1);
    let b = clip(&cache, dir.path(), 2);
    let mut worker = Worker {
        dir: dir.path().to_owned(),
        counts: Arc::clone(&cache.0.counts),
        clock: cache.0.clock,
        budget: N * 2,
        pin_ms: PIN_MS,
        used: 0,
        resident: Vec::new(),
    };
    a.prefetch();
    worker.load(rx.try_recv().unwrap());
    assert!(a.ready());
    b.prefetch();
    assert!(a.read(N - 1, 1, |_| {}));
    worker.load(rx.try_recv().unwrap());
    assert!(a.ready());
    assert!(!b.ready());
    assert_eq!(cache.stats()["budget_busy"], 1);
    b.slot.retry_ms.store(0, Relaxed);
    b.prefetch();
    let mut request = rx.try_recv().unwrap();
    request.since -= MAX_AGE;
    worker.load(request);
    assert_eq!(cache.stats()["timeouts"], 1);
    assert_eq!(cache.stats()["loads"], 1);
    assert_eq!(b.slot.state.load(Relaxed), EMPTY);
}

#[test]
#[ignore = "CPU microbenchmark, run with --ignored --nocapture"]
fn resident_packet_cost() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::new(dir.path()).unwrap();
    let line = clip(&cache, dir.path(), -263);
    line.prefetch();
    until(|| line.ready());
    let runs = 100_000;
    let start = Instant::now();
    for i in 0..runs {
        assert!(line.read((i % 5) * 960, 960, |pcm| {
            black_box(pcm);
        }));
    }
    let elapsed = start.elapsed().as_nanos();
    assert_eq!(cache.stats()["misses"], 0);
    println!(
        "packets={runs} ns_per_packet={} stats={}",
        elapsed / runs as u128,
        cache.stats()
    );
}
