//! CPU-only seek checks. Recorded Opus packets and published PCM stay outside
//! the repository. No decoder or loader writes to the live directory.

use super::*;
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

fn paths() -> (PathBuf, Vec<PathBuf>) {
    let dir = PathBuf::from(std::env::var_os("VICTORY_REVIEW_LIVE").unwrap());
    let trace = PathBuf::from(std::env::var_os("VICTORY_VOICE_TRACE").unwrap());
    assert!(dir.is_absolute() && trace.is_absolute());
    let mut tracks: Vec<_> = fs::read_dir(trace.join("trace"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .collect();
    tracks.sort();
    (dir, tracks)
}

fn fixture(budget: u64) -> (Bridge, mpsc::Receiver<Hit>, Vec<PathBuf>) {
    let (dir, tracks) = paths();
    let (events, rx) = mpsc::sync_channel(256);
    let bridge = Bridge {
        book: RwLock::new(Edition {
            active: Arc::new(files::reload(&dir, &Book::default(), budget).unwrap()),
            ..Default::default()
        }),
        events: Some(events),
        totals: Default::default(),
    };
    (bridge, rx, tracks)
}

fn frames(path: &Path) -> Vec<Vec<u8>> {
    let n = fs::read_dir(path).unwrap().count();
    assert!((1..=12_000).contains(&n));
    (0..n)
        .map(|i| fs::read(path.join(format!("{i}.opus"))).unwrap())
        .collect()
}

fn play(c: &mut Cursor, bridge: &Bridge, bytes: &[u8]) -> [f32; 960] {
    let mut pcm = [-1.; 960];
    c.receive(bridge, bytes, &mut pcm);
    pcm
}

#[test]
#[ignore = "Needs VICTORY_REVIEW_LIVE and VICTORY_VOICE_TRACE with unrelated raw Opus tracks"]
fn recorded_unregistered_neighbors() {
    check_neighbors(0);
    check_neighbors(2048 << 20);
}

fn check_neighbors(budget: u64) {
    let (b, rx, tracks) = fixture(budget);
    let book = Arc::clone(&b.book.read().unwrap().active);
    let mut false_hits = 0;
    let mut modified = 0;
    let mut tested = 0;
    for path in tracks {
        let id = path.file_name().unwrap().to_str().unwrap();
        if book.0.iter().any(|line| line.id == id.as_bytes()) {
            continue;
        }
        let mut cursor = Cursor::default();
        for (i, bytes) in frames(&path).iter().enumerate() {
            tested += 1;
            let pcm = play(&mut cursor, &b, bytes);
            modified += usize::from(pcm != [-1.; 960]);
            for hit in rx.try_iter() {
                let line = book.0.iter().find(|line| line.id == hit.id).unwrap();
                println!(
                    "unregistered={id} packet={i} mistaken_for={} replaced={} miss={:?}",
                    String::from_utf8_lossy(&hit.id),
                    hit.replaced,
                    line.stats.missed_at.load(Relaxed).checked_sub(1)
                );
                false_hits += 1;
            }
        }
    }
    println!(
        "packets={tested} false_hits={false_hits} changed={modified} streaming={}",
        book.3.is_some()
    );
    assert!(tested > 0);
    assert_eq!((false_hits, modified), (0, 0));
    if let Some(cache) = &book.3 {
        assert_eq!(cache.stats()["misses"], 0);
    }
}

fn midpoint(book: &Book, line: &Line, packets: &[Vec<u8>]) -> usize {
    assert_eq!(packets.len(), line.packets.len());
    (packets.len() / 2..packets.len() - 3)
        .find(|&n| {
            packets[n].len() >= 16
                && packets[n + 1].len() >= 16
                && book.1.get(&line.packets[n], &book.0).is_some()
        })
        .expect("no mid-stream anchor")
}

#[test]
#[ignore = "Needs published mono Opus tracks and LARP_VOICE_PRELOAD_MIB large enough for the edition"]
fn recorded_preloaded_midpoint_both_codecs() {
    let start = Instant::now();
    let (dir, tracks) = paths();
    let b = files::preload(dir, false).unwrap();
    let book = Arc::clone(&b.book.read().unwrap().active);
    assert!(
        book.3.is_none(),
        "set LARP_VOICE_PRELOAD_MIB to fit the pack"
    );
    let bytes: usize = book
        .0
        .iter()
        .filter_map(|line| line.samples.as_ref())
        .map(|s| s.len() * 2)
        .sum();
    println!("preloaded_bytes={bytes} elapsed={:?}", start.elapsed());
    let mut tested = 0;
    for path in tracks {
        let id = path.file_name().unwrap().to_str().unwrap();
        let Some(line) = book.0.iter().find(|line| line.id == id.as_bytes()) else {
            continue;
        };
        let Some(samples) = &line.samples else {
            continue;
        };
        if !line.scene || samples.len() < 12_000 {
            continue;
        }
        let packets = frames(&path);
        let i = midpoint(&book, line, &packets);
        let offset = line.packets[..i].iter().map(|p| p.frames).sum::<usize>() - line.skip;
        runtime::check_first_packet(&b, &packets[i], &samples[offset..offset + 960]);
        tested += 1;
    }
    println!("preloaded_seeks={tested} codecs=2 frames_per_seek=960");
    assert!(tested > 0);
}

#[test]
#[ignore = "Needs VICTORY_REVIEW_LIVE and VICTORY_VOICE_TRACE with published mono Opus tracks"]
fn recorded_cold_midpoint_then_cached_replay() {
    let (b, rx, tracks) = fixture(0);
    let book = Arc::clone(&b.book.read().unwrap().active);
    let mut tested = 0;
    for path in tracks {
        let id = path.file_name().unwrap().to_str().unwrap();
        let Some(line) = book.0.iter().find(|line| line.id == id.as_bytes()) else {
            continue;
        };
        let Some(clip) = line.clip.as_ref() else {
            continue;
        };
        if !line.scene || clip.len() < 12_000 {
            continue;
        }
        let packets = frames(&path);
        let i = midpoint(&book, line, &packets);
        let mut cursor = Cursor::default();
        let start = Instant::now();
        assert_eq!(play(&mut cursor, &b, &packets[i]), [-1.; 960]);
        let submit = start.elapsed();
        while !clip.ready() {
            assert!(start.elapsed() < Duration::from_secs(3));
            std::thread::sleep(Duration::from_millis(1));
        }
        println!(
            "id={id} packet={i} submit={submit:?} ready={:?}",
            start.elapsed()
        );
        assert_ne!(play(&mut cursor, &b, &packets[i + 1]), [-1.; 960]);
        assert!(rx.try_recv().unwrap().replaced);
        cursor.reset();
        assert_ne!(play(&mut cursor, &b, &packets[i]), [-1.; 960]);
        tested += 1;
    }
    let stats = book.3.as_ref().unwrap().stats();
    println!("cold_seeks={tested} stream={stats}");
    assert!(tested > 0);
    assert_eq!(stats["misses"], 0);
}
