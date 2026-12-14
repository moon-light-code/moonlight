//! Synthetic v2 publications plus an opt-in A/B run using a real Studio export.
use super::super::{Bridge, Cursor, Edition, files};
use super::*;
use std::{
    fs,
    path::PathBuf,
    sync::{Arc, RwLock, mpsc},
    time::{Duration, Instant},
};

fn publish(dir: &Path, bytes: &[u8]) {
    let name = blake3::hash(bytes).to_hex();
    fs::create_dir_all(dir.join("indices")).unwrap();
    fs::write(dir.join(format!("indices/{name}.bin")), bytes).unwrap();
    fs::write(
        dir.join("current.json"),
        format!(r#"{{"version":2,"index":"{name}"}}"#),
    )
    .unwrap();
}
fn packet(n: u8) -> [u8; 32] {
    [n; 32]
}
fn catalogue(dir: &Path) -> Vec<u8> {
    let size = 960 * 8u32;
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + size * 2).to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend(48000u32.to_le_bytes());
    wav.extend(96000u32.to_le_bytes());
    wav.extend(b"\x02\0\x10\0data");
    wav.extend((size * 2).to_le_bytes());
    wav.extend((0..size).flat_map(|i| (i as i16).to_le_bytes()));
    let hash = blake3::hash(&wav);
    fs::create_dir_all(dir.join("takes")).unwrap();
    fs::write(dir.join(format!("takes/{hash}.wav")), &wav).unwrap();
    let mut data = b"VODKAV02".to_vec();
    data.extend(1u32.to_le_bytes());
    data.extend(8u32.to_le_bytes());
    data.extend([0xaa; 12]);
    data.extend(size.to_le_bytes());
    data.extend(0u16.to_le_bytes());
    data.extend(8u16.to_le_bytes());
    data.extend(7u32.to_le_bytes());
    data.extend(hash.as_bytes());
    for i in 0..8 {
        data.extend(blake3::hash(&packet(i)).as_bytes());
        data.extend(960u16.to_le_bytes());
    }
    data.extend(&wav[44..44 + PREFIX * 2]);
    data
}

#[test]
fn cached_snapshot_cannot_override_newer_edits() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let data = catalogue(dir);
    publish(dir, &data);
    let source = b"source edition";
    let marker = serde_json::json!({"version":2,"index":blake3::hash(&data).to_string(),"source":blake3::hash(source).to_string()});
    fs::write(dir.join("stream.json"), marker.to_string()).unwrap();
    assert!(cached(dir, source).is_some());
    assert!(cached(dir, b"edited edition").is_none());
    fs::write(dir.join("stream.json"), b"{").unwrap();
    assert!(cached(dir, source).is_none());
}

#[test]
#[cfg(any(windows, unix))]
fn rejects_linked_files_and_subdirectories() {
    #[cfg(unix)]
    use std::os::unix::fs::{symlink as symlink_dir, symlink as symlink_file};
    #[cfg(windows)]
    use std::os::windows::fs::{symlink_dir, symlink_file};

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let data = catalogue(dir);
    publish(dir, &data);
    assert!(files::load(dir).is_ok());

    let external = tempfile::tempdir().unwrap();
    let target = external.path().join("target");
    let descriptor = dir.join("current.json");
    fs::rename(&descriptor, &target).unwrap();
    if let Err(error) = symlink_file(&target, &descriptor) {
        #[cfg(windows)]
        if error.raw_os_error() == Some(1314) {
            eprintln!("Windows needs Developer Mode or symlink creation privileges");
            return;
        }
        panic!("creating a test symlink: {error}");
    }
    assert!(files::load(dir).is_err());
    fs::remove_file(&descriptor).unwrap();
    fs::rename(&target, &descriptor).unwrap();

    let indices = dir.join("indices");
    let moved = external.path().join("indices");
    fs::rename(&indices, &moved).unwrap();
    symlink_dir(&moved, &indices).unwrap();
    assert!(files::load(dir).is_err());

    let take = blake3::Hash::from_bytes(data[40..72].try_into().unwrap()).to_hex();
    let wav = dir.join("takes").join(format!("{take}.wav"));
    fs::rename(&wav, &target).unwrap();
    symlink_file(&target, &wav).unwrap();
    assert!(files::take(dir, &take, 8 * 960).is_err());

    // Both an existing destination and a dangling link must stay untouched.
    let original = fs::read(&target).unwrap();
    symlink_file(&target, dir.join("missing.jsonl")).unwrap();
    let absent = external.path().join("absent");
    symlink_file(&absent, dir.join("last.json")).unwrap();
    let hit = super::super::Hit {
        id: [b'a'; 24],
        replaced: false,
    };
    assert!(files::event(dir, hit, 1).is_err());
    assert_eq!(fs::read(&target).unwrap(), original);
    assert!(!absent.exists());
    assert!(dir.join("last.json").is_symlink());
}

#[test]
fn rejects_oversize_reads_and_hard_linked_descriptors_and_journals() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let bytes = b"unchanged";
    let path = dir.join("original");
    fs::write(&path, bytes).unwrap();
    assert_eq!(files::read(&path, bytes.len() as u64).unwrap(), bytes);
    assert!(files::read(&path, bytes.len() as u64 - 1).is_err());
    let alias = dir.join("missing.jsonl");
    fs::hard_link(&path, &alias).unwrap();
    assert!(files::read(&alias, 1024).is_err());
    let hit = super::super::Hit {
        id: [b'a'; 24],
        replaced: false,
    };
    files::event(dir, hit, 1).unwrap();
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(fs::read(&alias).unwrap(), bytes);
}

#[test]
fn shared_wavs_still_require_the_exact_digest() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let data = catalogue(dir);
    let key = blake3::Hash::from_bytes(data[40..72].try_into().unwrap()).to_hex();
    let path = dir.join(format!("takes/{key}.wav"));
    let alias = dir.join("other-pack.wav");
    fs::hard_link(&path, &alias).unwrap();
    assert!(files::take(dir, &key, 8 * 960).is_ok());
    let mut wav = fs::read(&alias).unwrap();
    wav[44] ^= 1;
    fs::write(&alias, wav).unwrap();
    assert!(files::take(dir, &key, 8 * 960).is_err());
}

#[test]
fn rejects_impossible_layouts_even_with_a_matching_digest() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let data = catalogue(dir);
    let reject = |bytes: &[u8]| {
        publish(dir, bytes);
        assert!(files::load(dir).is_err());
    };
    reject(b"VODKAV02\0\0\0\0\0\0\0\0");
    // Both lengths are even, but neither fits the declared intro.
    reject(&data[..data.len() - 2]);
    reject(&[&data[..], &[0, 0]].concat());
    for (offset, value) in [(8, 200_001u32), (12, 32_000_001), (28, u32::MAX), (36, 5)] {
        let mut bad = data.clone();
        bad[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        reject(&bad);
    }
    let mut two = data.clone();
    two[8..12].copy_from_slice(&2u32.to_le_bytes());
    two[12..16].copy_from_slice(&16u32.to_le_bytes());
    let second = two.len();
    two.extend_from_slice(&data[16..]);
    reject(&two); // duplicate line id
    two[second] ^= 1;
    publish(dir, &two);
    assert_eq!(files::load(dir).unwrap().0.len(), 2);
    two[34..36].copy_from_slice(&16u16.to_le_bytes());
    reject(&two); // the first line claims all packets
}

#[test]
fn rejects_malformed_and_rewritten_indexes() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let data = catalogue(dir);
    for (offset, byte) in [(0, 0), (8, 2), (12, 7), (34, 0), (36, 4), (104, 0)] {
        let mut bad = data.clone();
        bad[offset] = byte;
        publish(dir, &bad);
        assert!(files::load(dir).is_err(), "offset {offset}");
    }
    publish(dir, &data[..data.len() - 1]);
    assert!(files::load(dir).is_err());
    publish(dir, &data);
    let mut changed = data.clone();
    *changed.last_mut().unwrap() ^= 1;
    fs::write(
        dir.join(format!("indices/{}.bin", blake3::hash(&data))),
        changed,
    )
    .unwrap();
    assert!(files::load(dir).is_err());
    fs::write(
        dir.join("current.json"),
        r#"{"version":2,"index":"../other"}"#,
    )
    .unwrap();
    assert!(files::load(dir).is_err());
}

fn bridge(book: Book) -> Bridge {
    Bridge {
        book: RwLock::new(Edition {
            active: Arc::new(book),
            ..Default::default()
        }),
        events: Some(mpsc::sync_channel(4).0),
        totals: Default::default(),
    }
}

#[test]
fn preload_is_all_or_nothing_and_checks_the_embedded_intro() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut data = catalogue(dir);
    publish(dir, &data);
    let budget = 2 * 8 * 960;
    let load = |limit| files::reload(dir, &Book::default(), limit);
    assert!(load(budget - 1).unwrap().0[0].clip.is_some());
    let book = load(budget).unwrap();
    assert!(book.3.is_none() && book.0[0].clip.is_none());
    let next = files::reload(dir, &book, budget).unwrap();
    assert!(Arc::ptr_eq(
        book.0[0].samples.as_ref().unwrap(),
        next.0[0].samples.as_ref().unwrap()
    ));
    let mut pcm = [-1.; 960];
    Cursor::default().receive(&bridge(book), &packet(5), &mut pcm);
    for (i, sample) in pcm.iter().enumerate() {
        assert_eq!(*sample, (5 * 960 + i) as f32 / 32768.);
    }
    // The index has its own valid digest, but no longer matches the WAV.
    *data.last_mut().unwrap() ^= 1;
    publish(dir, &data);
    assert!(files::reload(dir, &next, budget).is_err());
    fs::rename(dir.join("takes"), dir.join("moved")).unwrap();
    assert!(load(budget - 1).is_ok());
    assert!(load(budget).is_err());
}

#[test]
fn cursor_keeps_version_across_prefix_and_stereo_tail() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    publish(dir, &catalogue(dir));
    let book = files::load(dir).unwrap();
    let clip = Arc::clone(book.0[0].clip.as_ref().unwrap());
    assert!(!clip.ready());
    let b = bridge(book);
    let mut cursor = Cursor::default();
    for i in 0..8 {
        if i == 1 {
            b.book.write().unwrap().active = Arc::default();
        }
        if i == 4 {
            let start = Instant::now();
            while !clip.ready() {
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let mut out = [-1.; 1920];
        let bytes = packet(i);
        // The real channel selector validates the Opus TOC. Exercise the
        // replacement stage directly for these synthetic packet hashes.
        cursor.receive_channels(&b, &bytes, &mut out, 2);
        for (frame, pair) in out.chunks_exact(2).enumerate() {
            let expected = (i as usize * 960 + frame) as f32 / 32768.;
            assert_eq!(pair, [expected; 2]);
        }
    }
    assert!(cursor.book.is_none());
}

#[test]
fn missing_tail_keeps_decoded_audio_and_never_switches_back_mid_line() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    publish(dir, &catalogue(dir));
    fs::rename(dir.join("takes"), dir.join("moved")).unwrap();
    let b = bridge(files::load(dir).unwrap());
    let mut cursor = Cursor::default();
    for i in 4..8 {
        let mut pcm = [-0.7; 960];
        cursor.receive(&b, &packet(i), &mut pcm);
        assert_eq!(pcm, [-0.7; 960]);
    }
    assert!(cursor.book.is_none());
}

#[test]
#[ignore = "Read two local editions and exercise the real WAV cache, no game or GPU"]
fn stream_real_catalogue() {
    let base = PathBuf::from(std::env::var_os("VICTORY_REVIEW_LIVE").unwrap());
    let dir = PathBuf::from(std::env::var_os("VICTORY_REVIEW_STREAM").unwrap());
    let start = Instant::now();
    let book = files::load(&dir).unwrap();
    let new = start.elapsed();
    let start = Instant::now();
    let previous = files::load(&base).unwrap();
    let old = start.elapsed();
    let sig = |b: &Book| {
        let mut rows: Vec<_> =
            b.0.iter()
                .map(|l| {
                    (
                        l.id,
                        l.skip,
                        l.scene,
                        l.packets.len(),
                        l.clip
                            .as_ref()
                            .map(|c| c.len())
                            .or_else(|| l.samples.as_ref().map(|p| p.len())),
                    )
                })
                .collect();
        rows.sort_unstable();
        rows
    };
    assert_eq!(sig(&book), sig(&previous));
    assert_eq!(book.1.len(), previous.1.len());
    let before = book.3.as_ref().unwrap().stats();
    assert_eq!(before["pcm_bytes"], 0);
    let mut latency = vec![];
    let mut pcm = 0;
    for line in &book.0 {
        let Some(clip) = &line.clip else { continue };
        pcm += 2 * clip.len();
        if latency.len() >= 256 || clip.len() <= PREFIX {
            continue;
        }
        let at = Instant::now();
        assert!(clip.read(0, 960, |_| {}));
        while !clip.ready() {
            assert!(at.elapsed() < Duration::from_secs(4), "tail timeout");
            std::thread::yield_now();
        }
        latency.push(at.elapsed().as_micros());
        assert!(clip.read(PREFIX, clip.len() - PREFIX, |s| assert_eq!(
            s.len(),
            clip.len() - PREFIX
        )));
    }
    latency.sort_unstable();
    let n = latency.len();
    assert_eq!(n, 256);
    let stats = book.3.as_ref().unwrap().stats();
    println!(
        "v1={old:?} v2={new:?} routes={} full_pcm_bytes={pcm} loads={n} p50_us={} p95_us={} p99_us={} max_us={} stats={stats}",
        book.0.len(),
        latency[n / 2],
        latency[n * 95 / 100],
        latency[n * 99 / 100],
        latency[n - 1]
    );
    assert_eq!(stats["misses"], 0);
    assert_eq!(stats["load_failures"], 0);
}

// Allocate an index beyond both legacy limits. It deliberately has no WAV
// directory: opening an edition must not touch the entire audio library.
#[test]
#[ignore = "Allocates a synthetic 90 MiB disk catalogue in the specified benchmark directory"]
fn stream_large_edition() {
    simulate::<11_000, 10, 5760>();
}

#[test]
#[ignore = "Needs 1.4 GB disk and 3 GB RAM for synthetic packet data"]
fn stream_catalogue_at_queue_scale() {
    simulate::<105_676, 144, 960>();
}

fn simulate<const N: u32, const P: u32, const FRAMES: u16>() {
    let path = PathBuf::from(std::env::var_os("VICTORY_REVIEW_STREAM").unwrap());
    let tmp = tempfile::tempdir_in(path.parent().unwrap()).unwrap();
    let dir = tmp.path();
    let samples = P * u32::from(FRAMES);
    let mut data = Vec::with_capacity(16 + N as usize * (56 + P as usize * 34 + 2 * PREFIX));
    data.extend_from_slice(b"VODKAV02");
    data.extend(N.to_le_bytes());
    data.extend((N * P).to_le_bytes());
    for id in 0..N {
        data.extend([0; 8]);
        data.extend(id.to_le_bytes());
        data.extend(samples.to_le_bytes());
        data.extend(0u16.to_le_bytes());
        data.extend((P as u16).to_le_bytes());
        data.extend(3u32.to_le_bytes());
        data.extend(blake3::hash(&id.to_le_bytes()).as_bytes());
        for i in 0..P {
            data.extend_from_slice(blake3::hash(&(id * P + i).to_le_bytes()).as_bytes());
            data.extend_from_slice(&FRAMES.to_le_bytes());
        }
        data.resize(data.len() + 2 * PREFIX, 0);
    }
    publish(dir, &data);
    let bytes = data.len();
    drop(data);
    let start = Instant::now();
    let b = files::load(dir).unwrap();
    let stats = b.3.as_ref().unwrap().stats();
    println!(
        "routes={N} anchors={} index_bytes={bytes} full_pcm_bytes={} elapsed={:?} stats={stats}",
        b.1.len(),
        u64::from(N) * u64::from(samples) * 2,
        start.elapsed()
    );
    assert_eq!(b.0.len(), N as usize);
    assert_eq!(b.1.len(), (N * P) as usize);
    assert_eq!(stats["pcm_bytes"], 0);
    assert_eq!(stats["prefix_bytes"], N as usize * 2 * PREFIX);
}

// Unlike the latency probe this replay never polls ready. Interleave four
// speakers on the same timeline; the fifth packet crosses the 80 ms prefix.
#[test]
#[ignore = "Needs a real streaming export in VICTORY_REVIEW_STREAM"]
fn stream_replay_overlapping_lines() {
    let dir = PathBuf::from(std::env::var_os("VICTORY_REVIEW_STREAM").unwrap());
    let b = files::load(&dir).unwrap();
    let clips: Vec<_> =
        b.0.iter()
            .filter_map(|line| line.clip.as_ref())
            .filter(|c| c.len() >= 960 * 7)
            .take(64)
            .collect();
    assert_eq!(clips.len(), 64);
    let mut misses = 0;
    for group in clips.chunks_exact(4) {
        let start = Instant::now();
        for packet in 0..7 {
            let deadline = Duration::from_millis(packet * 20);
            std::thread::sleep(deadline.saturating_sub(start.elapsed()));
            for c in group {
                if !c.read(packet as usize * 960, 960, |pcm| assert_eq!(pcm.len(), 960)) {
                    misses += 1;
                }
            }
        }
    }
    let stats = b.3.as_ref().unwrap().stats();
    println!("overlap=4 voices=64 packets=448 misses={misses} stats={stats}");
    assert_eq!(stats["load_failures"], 0);
    assert_eq!(misses, 0);
}
