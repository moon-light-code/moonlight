//! Single publisher for the local live directory. An incomplete update never
//! exposes a partial set of recordings to the title. Keep retired editions
//! alive here so a decoder dropping its cursor does not free a large book.
//! Copyright (C) 2026 the VIctory contributors. GPL-3.0-or-later.
use super::{Book, Bridge, Edition, Hit, Line, Packet, Relaxed, Totals, binary, global, stream};
mod access;
use access::Access;
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Read, Write},
    path::Path,
    sync::{Arc, RwLock, mpsc},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Deserialize)]
struct Manifest {
    version: u32,
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    #[serde(default)]
    scene: bool,
    #[serde(default)]
    standalone: bool,
    id: String,
    samples: usize,
    skip: usize,
    packets: Vec<Stamp>,
    take: Option<String>,
}

#[derive(Deserialize)]
struct Stamp {
    hash: String,
    frames: usize,
}

pub(super) fn check(ok: bool, msg: &'static str) -> io::Result<()> {
    if ok {
        Ok(())
    } else {
        Err(io::Error::new(io::ErrorKind::InvalidData, msg))
    }
}

fn plain(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return false; // Includes directory junctions.
        }
    }
    !meta.is_symlink()
}

// The user selects a trusted root. Pack files are either directly inside
// it or one level below it in takes/ or indices/. Check both components
// before opening, including dangling links that look absent to exists().
fn regular(path: &Path) -> io::Result<fs::Metadata> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing voice directory"))?;
    let dir = fs::symlink_metadata(parent)?;
    check(dir.is_dir() && plain(&dir), "invalid voice directory")?;
    let meta = fs::symlink_metadata(path)?;
    check(meta.is_file() && plain(&meta), "invalid voice file")?;
    Ok(meta)
}

pub(super) fn open(path: &Path) -> io::Result<fs::File> {
    access::open(path, Access::Read)
}

fn log_exists(path: &Path) -> io::Result<bool> {
    match open(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

pub(super) fn read(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    bounded(open(path)?, limit)
}

fn bounded(file: fs::File, limit: u64) -> io::Result<Vec<u8>> {
    let meta = file.metadata()?;
    check(meta.is_file() && meta.len() <= limit, "oversize file")?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(meta.len().saturating_add(1))
        .read_to_end(&mut bytes)?;
    check(bytes.len() as u64 == meta.len(), "file changed")?;
    Ok(bytes)
}

pub(super) fn hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub(super) const MAX_SAMPLES: usize = 48_000 * 180;
pub(super) const MAX_PACKETS: usize = 12_000;

pub(super) fn extent(samples: usize, skip: usize, packets: usize) -> io::Result<()> {
    check(
        (1..=MAX_SAMPLES).contains(&samples)
            && skip <= 5760
            && (1..=MAX_PACKETS).contains(&packets),
        "invalid voice extent",
    )
}

pub(super) fn packet_frames(frames: usize) -> io::Result<()> {
    check(
        (120..=5760).contains(&frames) && frames.is_multiple_of(120),
        "bad voice frames",
    )
}

pub(super) fn take(dir: &Path, key: &str, count: usize) -> io::Result<Vec<i16>> {
    check(
        hex(key, 64) && (1..=MAX_SAMPLES).contains(&count),
        "bad take id or length",
    )?;
    let size = 44 + 2 * count;
    let path = dir.join("takes").join(format!("{key}.wav"));
    let bytes = bounded(access::open(&path, Access::Take)?, size as u64)?;
    check(
        bytes.len() == size && blake3::hash(&bytes).to_hex().as_str() == key,
        "take checksum",
    )?;
    check(
        &bytes[..4] == b"RIFF"
            && bytes[4..8] == ((size - 8) as u32).to_le_bytes()
            && &bytes[8..20] == b"WAVEfmt \x10\0\0\0"
            && &bytes[20..24] == b"\x01\0\x01\0"
            && bytes[24..28] == 48000u32.to_le_bytes()
            && bytes[28..32] == 96000u32.to_le_bytes()
            && &bytes[32..40] == b"\x02\0\x10\0data"
            && bytes[40..44] == ((size - 44) as u32).to_le_bytes(),
        "expected canonical PCM16 mono 48 kHz",
    )?;
    Ok(bytes[44..]
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(i16::from_le_bytes)
        .collect())
}

#[cfg(test)]
pub(super) fn load(dir: &Path) -> io::Result<Book> {
    reload(dir, &Book::default(), 0)
}

fn previous_pcm(active: &Book) -> HashMap<[u8; 24], &Arc<[i16]>> {
    active
        .0
        .iter()
        .filter_map(|line| Some((line.id, line.samples.as_ref()?)))
        .collect()
}

fn share(pcm: Vec<i16>, previous: Option<&Arc<[i16]>>) -> Arc<[i16]> {
    match previous {
        Some(old) if old.as_ref() == pcm.as_slice() => Arc::clone(old),
        _ => pcm.into(),
    }
}

// Decide for the whole edition before touching any WAV. A partial warmup
// would make seek behaviour depend on catalogue order. Publish only after
// all requested audio has passed the same checks as a streamed take.
fn resident(dir: &Path, active: &Book, mut book: Book, budget: u64) -> io::Result<Book> {
    if budget == 0 {
        return Ok(book);
    }
    let bytes: u64 = book
        .0
        .iter()
        .filter_map(|line| line.clip.as_ref())
        .map(|clip| 2 * clip.len() as u64)
        .sum();
    if bytes > budget {
        tracing::info!(
            bytes,
            budget,
            "voice pack exceeds preload budget, streaming"
        );
        return Ok(book);
    }
    let existing = previous_pcm(active);
    for line in &mut book.0 {
        if let Some(clip) = line.clip.take() {
            line.samples = Some(share(clip.load_pcm(dir)?, existing.get(&line.id).copied()));
        }
    }
    book.3 = None;
    tracing::info!(bytes, "voice pack preloaded");
    Ok(book)
}

// Keep immutable PCM shared across editions. Revalidate every file on the
// publisher thread even if the manifest still names the previous hash.
pub(super) fn reload(dir: &Path, active: &Book, budget: u64) -> io::Result<Book> {
    let json = read(&dir.join("current.json"), 64 << 20)?;
    if json.len() <= 1024 {
        if let Some(book) = binary::open(dir, &json)? {
            return resident(dir, active, book, budget);
        }
    } else if let Some(book) = binary::cached(dir, &json) {
        return resident(dir, active, book, budget);
    }
    let existing = previous_pcm(active);
    let manifest: Manifest = serde_json::from_slice(&json)?;
    check(
        manifest.version == 1 && manifest.entries.len() <= 10000,
        "unsupported catalogue",
    )?;
    let mut seen = HashSet::new();
    let mut lines = Vec::new();
    // Keep small legacy packages resident. Larger v1 editions retain their
    // publication-time WAV checks, but only keep the first 80 ms in RAM.
    let frames = manifest
        .entries
        .iter()
        .filter(|e| e.take.is_some())
        .try_fold(0usize, |n, e| n.checked_add(e.samples))
        .ok_or_else(|| io::Error::other("PCM length overflow"))?;
    let cache = (frames as u64 > (64 << 20).max(budget / 2))
        .then(|| stream::Cache::new(dir))
        .transpose()?;
    for entry in manifest.entries {
        check(
            hex(&entry.id, 24) && seen.insert(entry.id.clone()),
            "bad or duplicate id",
        )?;
        extent(entry.samples, entry.skip, entry.packets.len())?;
        check(
            !entry.standalone || (entry.scene && entry.take.is_some()),
            "invalid voice flags",
        )?;
        let mut packets = Vec::with_capacity(entry.packets.len());
        let mut total = 0;
        for stamp in entry.packets {
            packet_frames(stamp.frames)?;
            let hash = blake3::Hash::from_hex(stamp.hash)
                .map_err(|_| io::Error::other("bad packet hash"))?;
            packets.push(Packet {
                hash: *hash.as_bytes(),
                frames: stamp.frames,
            });
            total += stamp.frames;
        }
        check(entry.samples + entry.skip <= total, "truncated sequence")?;
        let mut id = [0; 24];
        id.copy_from_slice(entry.id.as_bytes());
        let mut clip = None;
        let data = if let Some(key) = entry.take {
            let pcm = take(dir, &key, entry.samples)?;
            if let Some(cache) = &cache {
                clip =
                    Some(cache.clip(&key, entry.samples, &pcm[..pcm.len().min(binary::PREFIX)])?);
                None
            } else {
                Some(share(pcm, existing.get(&id).copied()))
            }
        } else {
            None
        };
        lines.push(Line {
            clip,
            scene: entry.scene,
            stats: Default::default(),
            id,
            skip: entry.skip,
            end: entry.skip + entry.samples,
            packets,
            samples: data,
        });
    }
    let mut book = Book::new(lines);
    book.3 = cache;
    Ok(book)
}

pub(super) const LOG_BYTES: u64 = 2 << 20;

// PID alone may be recycled. Use the same timestamp for the whole process.
pub(super) fn session_ms() -> u64 {
    static SESSION: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *SESSION.get_or_init(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64
    })
}

fn missing(dir: &Path, hit: Hit, seq: u64, millis: u128) -> io::Result<()> {
    let record = serde_json::to_vec(&serde_json::json!({
        "id": String::from_utf8_lossy(&hit.id), "seq": seq,
        "at_ms": millis, "pid": std::process::id(), "session_ms": session_ms()
    }))?;
    append(dir, "missing", record)
}

fn append(dir: &Path, name: &str, mut record: Vec<u8>) -> io::Result<()> {
    let path = dir.join(format!("{name}.jsonl"));
    record.push(b'\n');
    check(record.len() as u64 <= LOG_BYTES, "oversize voice record")?;
    let mut file = access::open(&path, Access::Append)?;
    let len = file.metadata()?.len();
    check(len <= LOG_BYTES, "oversize voice log")?;
    if len > LOG_BYTES - record.len() as u64 {
        drop(file);
        let old = dir.join(format!("{name}.1.jsonl"));
        log_exists(&old)?;
        // Keep one previous segment per log. Leave old Studio archives alone.
        fs::rename(&path, old)?;
        file = fs::File::create_new(path)?;
    }
    file.write_all(&record)
}

// Keep a bounded record of decoded audio, even when the last event was
// ambience. This measures frames written before the game's own mixer.
#[cfg(test)]
pub(super) fn report(dir: &Path, edition: &Edition) -> io::Result<()> {
    report_to(
        dir,
        &edition.active,
        &mut Vec::new(),
        &Totals::default(),
        (edition.index.lines, edition.index.pairs),
    )
}

fn collect_routes(book: &Book, routes: &mut Vec<serde_json::Value>) {
    for line in &book.0 {
        if line.stats.samples.load(Relaxed) == 0
            && line.stats.starts.load(Relaxed) == 0
            && line.stats.missed_at.load(Relaxed) == 0
            && line.stats.skipped.load(Relaxed) == 0
        {
            continue;
        }
        let samples = line.stats.samples.swap(0, Relaxed);
        let starts = line.stats.starts.swap(0, Relaxed);
        let missed = line.stats.missed_at.swap(0, Relaxed);
        let skipped = line.stats.skipped.swap(0, Relaxed);
        if samples != 0 || starts != 0 || missed != 0 || skipped != 0 {
            let mut row = serde_json::json!({
                "id": String::from_utf8_lossy(&line.id),
                "starts": starts, "dub_frames": samples,
                "end_frame": line.stats.position.load(Relaxed)
            });
            if starts != 0 {
                let info = line.stats.start_info.load(Relaxed);
                if let Some(frame) = (info as u32).checked_sub(1) {
                    row["last_start_frame"] = frame.into();
                }
                if let Some(frame) = (info >> 32).checked_sub(1) {
                    row["last_cold_probe_frame"] = frame.into();
                }
            }
            if let Some(frame) = missed.checked_sub(1) {
                row["last_stream_miss_frame"] = frame.into();
            }
            if skipped != 0 {
                row["skipped_frames"] = skipped.into();
            }
            routes.push(row);
        }
    }
}

fn report_to(
    dir: &Path,
    book: &Book,
    retired: &mut Vec<Arc<Book>>,
    totals: &Totals,
    global: (u32, u32),
) -> io::Result<()> {
    let mut routes = Vec::new();
    // A take can finish after a catalogue refresh. Read counters before
    // retiring its last reference, including those from still-pinned lines.
    retired.retain(|old| {
        let pinned = Arc::strong_count(old) > 1;
        collect_routes(old, &mut routes);
        pinned
    });
    collect_routes(book, &mut routes);
    let mut mono = totals.mono.swap(0, Relaxed);
    let mut dual = totals.dual.swap(0, Relaxed);
    let mut stereo = totals.stereo.swap(0, Relaxed);
    if routes.is_empty() && mono == 0 && dual == 0 && stereo == 0 {
        return Ok(());
    }
    // Voice Studio accepts at most 64 KiB per JSON line. Split bursts
    // while charging the stream counters exactly once per interval.
    const PER_MESSAGE: usize = 192;
    for i in 0..routes.len().div_ceil(PER_MESSAGE).max(1) {
        let chunk = &routes[i * PER_MESSAGE..((i + 1) * PER_MESSAGE).min(routes.len())];
        let record = serde_json::to_vec(&serde_json::json!({
            "at_ms": SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis(),
            "pid": std::process::id(), "mono": mono, "dual": dual, "stereo": stereo,
            "session_ms": session_ms(), "global_lines": global.0, "global_pairs": global.1,
            "anchors": book.1.len(), "routes": chunk,
            "stream": book.3.as_ref().map(stream::Cache::stats),
        }))?;
        append(dir, "playback", record)?;
        (mono, dual, stereo) = (0, 0, 0);
    }
    Ok(())
}

pub(super) fn event(dir: &Path, hit: Hit, seq: u64) -> io::Result<()> {
    let name = "last.json";
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    if !hit.replaced
        && let Err(error) = missing(dir, hit, seq, millis)
    {
        tracing::warn!(%error, "cannot append missing voice event");
    }
    let json = serde_json::json!({
        "id": String::from_utf8_lossy(&hit.id), "seq": seq, "at_ms": millis, "replaced": hit.replaced
    });
    log_exists(&dir.join(name))?;
    let tmp = dir.join(format!(".{name}.{}.{}.tmp", std::process::id(), seq));
    let mut file = fs::File::create_new(&tmp)?;
    let result = file.write_all(json.to_string().as_bytes());
    drop(file);
    if let Err(e) = result.and_then(|_| fs::rename(&tmp, dir.join(name))) {
        let _ = fs::remove_file(tmp);
        return Err(e);
    }
    Ok(())
}

type Revision = Option<(SystemTime, u64)>;

fn revision(dir: &Path, file: &str) -> io::Result<Revision> {
    match regular(&dir.join(file)) {
        Ok(m) => Ok(Some((m.modified()?, m.len()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub(super) fn preload(dir: std::path::PathBuf, logs: bool) -> io::Result<Arc<Bridge>> {
    check(
        dir.is_absolute() && larp_core::ensure_outside_repo(&dir).is_ok(),
        "voice directory must be absolute and outside the checkout",
    )?;
    let dir = fs::canonicalize(dir)?;
    let budget = match std::env::var("LARP_VOICE_PRELOAD_MIB") {
        Ok(value) => match value.trim().parse::<u64>() {
            Ok(mib @ 0..=2048) => mib << 20,
            _ => {
                tracing::warn!("LARP_VOICE_PRELOAD_MIB must be 0..=2048, ignoring");
                0
            }
        },
        Err(_) => 0,
    };
    let stamp = revision(&dir, "current.json")?;
    let global_stamp = if logs {
        revision(&dir, global::FILE).unwrap_or_default()
    } else {
        None
    };
    let book = if stamp.is_some() {
        reload(&dir, &Book::default(), budget)?
    } else {
        Book::default()
    };
    let index = if global_stamp.is_some() {
        match global::Index::load(&dir) {
            Ok(index) => index,
            Err(error) if stamp.is_some() => {
                tracing::warn!(%error, "rejected global voice index");
                global::Index::default()
            }
            Err(error) => return Err(error),
        }
    } else {
        check(stamp.is_some(), "no voice catalogue or global index")?;
        global::Index::default()
    };
    check(
        revision(&dir, "current.json")? == stamp,
        "voice catalogue changed during startup",
    )?;
    tracing::info!(
        logs,
        lines = book.0.len(),
        anchors = book.1.len(),
        global_lines = index.lines,
        global_pairs = index.pairs,
        "Voice Studio ready"
    );
    spawn(
        dir,
        Edition {
            active: Arc::new(book),
            index,
        },
        stamp,
        global_stamp,
        logs,
        budget,
    )
}

fn spawn(
    dir: std::path::PathBuf,
    edition: Edition,
    stamp: Revision,
    global_stamp: Revision,
    logs: bool,
    budget: u64,
) -> io::Result<Arc<Bridge>> {
    let (events, rx) = mpsc::sync_channel(1024);
    let bridge = Arc::new(Bridge {
        book: RwLock::new(edition),
        events: logs.then_some(events),
        totals: Totals::default(),
    });
    // The bridge owns the sending end. Avoid keeping our own receiver
    // alive after the last connection and catalogue owner have gone away.
    let owner = Arc::downgrade(&bridge);
    std::thread::Builder::new()
        .name("victory-voice".into())
        .spawn(move || {
            let mut seq = 0u64;
            let mut previous = stamp;
            let mut last_global = global_stamp;
            let mut next = Instant::now();
            let mut retired = Vec::<Arc<Book>>::new();
            while let Some(worker) = owner.upgrade() {
                if Instant::now() >= next {
                    let (active, counts) = {
                        let edition = worker.book.read().unwrap_or_else(|e| e.into_inner());
                        (
                            Arc::clone(&edition.active),
                            (edition.index.lines, edition.index.pairs),
                        )
                    };
                    if logs {
                        if let Err(error) =
                            report_to(&dir, &active, &mut retired, &worker.totals, counts)
                        {
                            tracing::warn!(%error, "cannot append voice playback");
                        }
                    } else {
                        retired.retain(|book| Arc::strong_count(book) > 1);
                    }
                    let current = revision(&dir, "current.json").unwrap_or(previous);
                    if current != previous && retired.len() < 2 {
                        let updated = if current.is_some() {
                            reload(&dir, &active, budget)
                        } else {
                            Ok(Book::default())
                        };
                        match updated {
                            Ok(new) => {
                                tracing::info!(
                                    lines = new.0.len(),
                                    "Voice Studio catalogue loaded"
                                );
                                let new = Arc::new(new);
                                let mut lock =
                                    worker.book.write().unwrap_or_else(|e| e.into_inner());
                                let old = std::mem::replace(&mut lock.active, new);
                                drop(lock);
                                retired.push(old);
                            }
                            Err(error) => tracing::warn!(%error, "rejected Voice Studio catalogue"),
                        }
                        previous = current;
                    }
                    if logs
                        && let Ok(current) = revision(&dir, global::FILE)
                        && current != last_global
                    {
                        let updated = if current.is_some() {
                            global::Index::load(&dir)
                        } else {
                            Ok(global::Index::default())
                        };
                        match updated {
                            Ok(index) => {
                                tracing::info!(
                                    global_lines = index.lines,
                                    global_pairs = index.pairs,
                                    "Voice Studio global index refreshed"
                                );
                                let mut lock =
                                    worker.book.write().unwrap_or_else(|e| e.into_inner());
                                let old = std::mem::replace(&mut lock.index, index);
                                drop(lock);
                                drop(old);
                            }
                            Err(error) => tracing::warn!(%error, "rejected global voice index"),
                        }
                        last_global = current;
                    }
                    next = Instant::now() + Duration::from_millis(500);
                }
                drop(worker);
                let timeout = next.saturating_duration_since(Instant::now());
                if !logs {
                    std::thread::sleep(timeout);
                } else if let Ok(hit) = rx.recv_timeout(timeout) {
                    seq = seq.wrapping_add(1);
                    if let Err(error) = event(&dir, hit, seq) {
                        tracing::warn!(%error, "cannot publish voice event");
                    }
                }
            }
        })?;
    Ok(bridge)
}
