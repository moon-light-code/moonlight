//! The decoded-result store: the bytes a BCPack request with a file source
//! decoded to, kept across runs so that the same request again is a read
//! of the store and a copy, with no inflate and no BCPack decode.
//! With LARP_DSTORAGE_ARCHIVES=1 the same store also keeps plain file
//! reads and successfully decoded zlib blocks. The decoding bits in the
//! existing key separate these from BCPack and from each other.
//!
//! An entry is keyed by what decides its bytes: the file as the title
//! opened it (its path, size and modification time), the source offset and
//! size, the size between the zlib and BCPack stages (with zlib), the
//! options' decoding bits and the destination size. A request from a
//! memory source is never served, and a decode that failed is never
//! stored.
//!
//! Two files in `dstorage` of the cache: `data.bin`, records appended one
//! after another (magic, path length, key, path, decoded bytes), and
//! `index.bin`, one fixed record per entry (key, where its data record
//! starts, its lengths, the decoded bytes' CRC-32, the record's own CRC-32),
//! written after the data record. Both start with the store's identity: a
//! magic and the BLAKE3 of the store's format, the BCPack decoder's source
//! and tables, and this module's sources; another identity empties both.
//! At the start the index is read whole: a record whose CRC fails or that
//! points past the data is ignored, a torn record at the end and data no
//! record names (a run killed while writing) are cut off. A hit reads the
//! record and checks its magic, key, path and CRC before it is served; one
//! that fails is dropped from the index and decoded again.
//!
//! Entries are written by one thread from a queue of at most 256 MiB of
//! decoded bytes; a result that does not fit is not stored (counted). The
//! store stops taking entries at `LARP_DSTORAGE_CACHE_GB` of data
//! (256 by default).

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::fs::OpenOptions;
use std::hash::{BuildHasherDefault, Hash, Hasher};
use std::os::windows::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::{Acquire, Relaxed, Release}};
use std::sync::{Condvar, Mutex, OnceLock, RwLock};

use super::scratch::{RETAIN_CAP, Scratch};
use super::{BCPACK, MEMORY_SOURCE, Request, ZLIB};

/// `LARP_DSTORAGE_CACHE_CHECK=1`, diagnostics builds: a hit is decoded
/// as well and the two compared.
pub(crate) fn check() -> bool {
    static CHECK: OnceLock<bool> = OnceLock::new();
    cfg!(feature = "diagnostics")
        && *CHECK.get_or_init(|| std::env::var_os("LARP_DSTORAGE_CACHE_CHECK").is_some_and(|v| v == "1"))
}

const MAGIC: &[u8; 16] = b"larp dstorage\0\0\0";
/// The layout of the two files.
const FORMAT: u32 = 1;
/// Magic and identity.
const HEADER: u64 = 48;
const KEY: usize = 48;
/// Key, data offset, path length, decoded length, decoded CRC, own CRC.
const INDEX_RECORD: usize = KEY + 8 + 4 + 4 + 4 + 4;
const RECORD_MAGIC: u32 = u32::from_le_bytes(*b"LDSR");
/// Magic, path length, key.
const RECORD_HEAD: usize = 4 + 4 + KEY;
/// Decoded bytes waiting for the writer.
const QUEUE_BYTES: u64 = 256 << 20;
const DEFAULT_CAP_GB: u64 = 256;
/// Without LARP_DSTORAGE_CACHE_GB, archive caching keeps game data too:
/// use a cap that fits beside a typical game on one SSD.
const ARCHIVE_DEFAULT_CAP_GB: u64 = 32;
/// Payloads up to this size are merged with their record header into one write.
const WRITE_MERGE_MAX: usize = 16 << 10;
/// Records read per chunk when loading `index.bin` at startup (~64 KiB).
const INDEX_CHUNK_RECORDS: usize = (64 << 10) / INDEX_RECORD;

const FILE_SHARE_READ: u32 = 1;
const FILE_SHARE_WRITE: u32 = 2;

/// Once installed in STORE, the store is being read, serving, or failed
/// to open (nothing served or stored).
const LOADING: u8 = 1;
const READY: u8 = 2;
const FAILED: u8 = 3;

// Counts since the last report (the last two are the store's size).
static HITS: AtomicU64 = AtomicU64::new(0);
static HIT_BYTES: AtomicU64 = AtomicU64::new(0);
static MISSES: AtomicU64 = AtomicU64::new(0);
static BAD: AtomicU64 = AtomicU64::new(0);
static MEMORY: AtomicU64 = AtomicU64::new(0);
static UNREADY: AtomicU64 = AtomicU64::new(0);
static UNKNOWN_FILE: AtomicU64 = AtomicU64::new(0);
static STORED: AtomicU64 = AtomicU64::new(0);
static STORED_BYTES: AtomicU64 = AtomicU64::new(0);
static DUPLICATES: AtomicU64 = AtomicU64::new(0);
static CHECKED: AtomicU64 = AtomicU64::new(0);
static DIFFERENT: AtomicU64 = AtomicU64::new(0);
static ENTRIES: AtomicU64 = AtomicU64::new(0);
static DATA_END: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct KeyHasher(u64);

impl Hasher for KeyHasher {
    #[inline]
    fn finish(&self) -> u64 {
        let mut h = self.0;
        h ^= h >> 33;
        h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
        h ^= h >> 33;
        h
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
}

type IndexMap = HashMap<Key, Loc, BuildHasherDefault<KeyHasher>>;

struct Store {
    data: PathBuf,
    cap: u64,
    state: AtomicU8,
    /// By the exact 48-byte request key: where the entry's data record is.
    index: RwLock<IndexMap>,
    queue: Mutex<VecDeque<Entry>>,
    wake: Condvar,
    writing: AtomicBool,
    full: AtomicBool,
    pending: AtomicU64,
    dropped: AtomicU64,
    over_cap: AtomicU64,
}

impl Store {
    fn new(dir: &Path, cap: u64) -> Self {
        Self {
            data: dir.join("data.bin"),
            cap,
            state: AtomicU8::new(LOADING),
            index: RwLock::new(IndexMap::default()),
            queue: Mutex::new(VecDeque::new()),
            wake: Condvar::new(),
            writing: AtomicBool::new(true),
            full: AtomicBool::new(false),
            pending: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            over_cap: AtomicU64::new(0),
        }
    }

    fn stop_writing(&self) {
        // Serialize closure with put's last admission check. Free potentially
        // large payloads only after releasing the queue lock.
        let discarded = {
            let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
            self.writing.store(false, Release);
            std::mem::take(&mut *queue)
        };
        drop(discarded);
    }

    fn fail_startup(&self) {
        self.stop_writing();
        self.state.store(FAILED, Release);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Loc {
    offset: u64,
    path_len: u32,
    len: u32,
    crc: u32,
}

impl Loc {
    fn record_len(&self) -> u64 {
        (RECORD_HEAD + self.path_len as usize + self.len as usize) as u64
    }
}

struct Entry {
    key: Key,
    path: Box<str>,
    bytes: Kept,
}

static STORE: OnceLock<Store> = OnceLock::new();

fn parse_cap_bytes(raw: Option<&str>, archives: bool) -> u64 {
    raw.and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(if archives { ARCHIVE_DEFAULT_CAP_GB } else { DEFAULT_CAP_GB })
        .saturating_mul(1 << 30)
}

/// Keeps decoded results in `dir` (a folder of the cache) across runs. The
/// store is read on a thread of its own; until it is, nothing is served.
pub(crate) fn open(dir: PathBuf) {
    let cap = parse_cap_bytes(std::env::var("LARP_DSTORAGE_CACHE_GB").ok().as_deref(), archives());
    let store = Store::new(&dir, cap);
    if STORE.set(store).is_err() {
        return;
    }
    let Some(store) = STORE.get() else { return };
    let started = std::thread::Builder::new()
        .name("dstorage store".into())
        .spawn(move || match load(store, &dir) {
            Ok(files) => {
                store.state.store(READY, Release);
                write(store, files);
            }
            Err(error) => {
                store.fail_startup();
                tracing::warn!(dir = %dir.display(), %error, "dstorage store: cannot be opened; nothing is stored or served");
            }
        });
    if started.is_err() {
        store.fail_startup();
    }
}

/// The store's identity: its format and the decoder (its source and
/// tables), which fix an entry's bytes. A change to what a key means or
/// to the stages before the decoder (`super::unpacked_source`) raises
/// [`FORMAT`].
fn identity() -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(&FORMAT.to_le_bytes());
    for part in larp_formats::bcpack::IDENTITY {
        hash.update(&(part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    // the A/B switch changes what the decoder writes for BC7
    hash.update(&[u8::from(larp_formats::bcpack::old_bc7_reading())]);
    *hash.finalize().as_bytes()
}

/// The open data and index files and where each ends.
struct Files {
    data: std::fs::File,
    index: std::fs::File,
    data_end: u64,
    index_end: u64,
}

pub(super) fn read_all_at(file: &std::fs::File, mut out: &mut [u8], mut at: u64) -> std::io::Result<()> {
    while !out.is_empty() {
        match file.seek_read(out, at)? {
            0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            n => {
                out = &mut out[n..];
                at += n as u64;
            }
        }
    }
    Ok(())
}

fn write_all_at(file: &std::fs::File, mut bytes: &[u8], mut at: u64) -> std::io::Result<()> {
    while !bytes.is_empty() {
        match file.seek_write(bytes, at)? {
            0 => return Err(std::io::ErrorKind::WriteZero.into()),
            n => {
                bytes = &bytes[n..];
                at += n as u64;
            }
        }
    }
    Ok(())
}

/// Opens the two files (emptied if another identity made them) and reads
/// the index.
fn load(store: &Store, dir: &Path) -> std::io::Result<Files> {
    let open = |name: &str| {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            // A second process does not write the same store.
            .share_mode(FILE_SHARE_READ)
            .open(dir.join(name))
    };
    let (data, index) = (open("data.bin")?, open("index.bin")?);
    let mut header = [0u8; HEADER as usize];
    header[..16].copy_from_slice(MAGIC);
    header[16..].copy_from_slice(&identity());
    let ours = |file: &std::fs::File| {
        let mut found = [0u8; HEADER as usize];
        read_all_at(file, &mut found, 0).is_ok() && found == header
    };
    if !(ours(&data) && ours(&index)) {
        let had = data.metadata()?.len();
        data.set_len(0)?;
        index.set_len(0)?;
        write_all_at(&data, &header, 0)?;
        write_all_at(&index, &header, 0)?;
        tracing::info!(
            dir = %dir.display(),
            emptied_mb = had >> 20,
            "dstorage store: new (another decoder, format or none before)"
        );
        return Ok(Files {
            data,
            index,
            data_end: HEADER,
            index_end: HEADER,
        });
    }
    let data_len = data.metadata()?.len();
    let index_len = index.metadata()?.len();
    let whole = (index_len - HEADER) as usize / INDEX_RECORD;
    let mut map = IndexMap::with_capacity_and_hasher(whole, Default::default());
    let (mut data_end, mut bad) = (HEADER, 0u64);
    let mut chunk = vec![0u8; INDEX_CHUNK_RECORDS.min(whole.max(1)) * INDEX_RECORD];
    let mut remaining = whole;
    let mut at = HEADER;
    while remaining > 0 {
        let take = remaining.min(INDEX_CHUNK_RECORDS);
        let bytes = take * INDEX_RECORD;
        read_all_at(&index, &mut chunk[..bytes], at)?;
        for record in chunk[..bytes].chunks_exact(INDEX_RECORD) {
            let word = |off: usize| u32::from_le_bytes(record[off..off + 4].try_into().unwrap_or_default());
            let own = word(INDEX_RECORD - 4);
            let loc = Loc {
                offset: u64::from_le_bytes(record[KEY..KEY + 8].try_into().unwrap_or_default()),
                path_len: word(KEY + 8),
                len: word(KEY + 12),
                crc: word(KEY + 16),
            };
            if zlib_rs::crc32::crc32(0, &record[..INDEX_RECORD - 4]) != own
                || loc.offset < HEADER
                || loc.offset.saturating_add(loc.record_len()) > data_len
            {
                bad += 1;
                continue;
            }
            let key = Key(record[..KEY].try_into().unwrap_or([0; KEY]));
            // A later record of a key (one stored again after a bad read) wins.
            map.insert(key, loc);
            data_end = data_end.max(loc.offset + loc.record_len());
        }
        remaining -= take;
        at += bytes as u64;
    }
    let index_end = HEADER + (whole * INDEX_RECORD) as u64;
    if index_len > index_end {
        index.set_len(index_end)?;
    }
    if data_len > data_end {
        data.set_len(data_end)?;
    }
    ENTRIES.store(map.len() as u64, Relaxed);
    DATA_END.store(data_end, Relaxed);
    tracing::info!(
        dir = %dir.display(),
        archives = ?archive_mode(),
        entries = map.len(),
        mb = data_end >> 20,
        cap_gb = store.cap >> 30,
        bad_records = bad,
        torn_index_bytes = index_len - index_end,
        unindexed_data_bytes = data_len - data_end,
        "dstorage store: read"
    );
    *store.index.write().unwrap_or_else(|e| e.into_inner()) = map;
    Ok(Files {
        data,
        index,
        data_end,
        index_end,
    })
}

enum WriteOutcome {
    Stored,
    Duplicate,
    OverCap,
    Oversized,
}

/// Appends one entry to `files` and publishes it into `store.index`, reusing
/// `write_buf` across calls to avoid per-entry heap allocations and extra
/// `seek_write` syscalls.
fn append_entry(
    store: &Store,
    files: &mut Files,
    entry: &Entry,
    write_buf: &mut Vec<u8>,
) -> std::io::Result<WriteOutcome> {
    if store.index.read().unwrap_or_else(|e| e.into_inner()).contains_key(&entry.key) {
        return Ok(WriteOutcome::Duplicate);
    }
    let bytes = &entry.bytes.data;
    let (Ok(path_len), Ok(len)) = (u32::try_from(entry.path.len()), u32::try_from(bytes.len())) else {
        return Ok(WriteOutcome::Oversized);
    };
    let loc = Loc {
        offset: files.data_end,
        path_len,
        len,
        crc: zlib_rs::crc32::crc32(0, bytes),
    };
    if files.data_end.saturating_add(loc.record_len()) > store.cap {
        return Ok(WriteOutcome::OverCap);
    }
    let head_len = RECORD_HEAD + entry.path.len();
    let merge = bytes.len() <= WRITE_MERGE_MAX;
    write_buf.clear();
    write_buf.reserve(if merge { head_len + bytes.len() } else { head_len });
    write_buf.extend_from_slice(&RECORD_MAGIC.to_le_bytes());
    write_buf.extend_from_slice(&loc.path_len.to_le_bytes());
    write_buf.extend_from_slice(&entry.key.0);
    write_buf.extend_from_slice(entry.path.as_bytes());
    if merge {
        write_buf.extend_from_slice(bytes);
    }
    let mut record = [0u8; INDEX_RECORD];
    record[..KEY].copy_from_slice(&entry.key.0);
    record[KEY..KEY + 8].copy_from_slice(&loc.offset.to_le_bytes());
    record[KEY + 8..KEY + 12].copy_from_slice(&loc.path_len.to_le_bytes());
    record[KEY + 12..KEY + 16].copy_from_slice(&loc.len.to_le_bytes());
    record[KEY + 16..KEY + 20].copy_from_slice(&loc.crc.to_le_bytes());
    let own = zlib_rs::crc32::crc32(0, &record[..INDEX_RECORD - 4]);
    record[INDEX_RECORD - 4..].copy_from_slice(&own.to_le_bytes());

    if merge {
        write_all_at(&files.data, write_buf, loc.offset)?;
    } else {
        write_all_at(&files.data, write_buf, loc.offset)?;
        write_all_at(&files.data, bytes, loc.offset + head_len as u64)?;
    }
    write_all_at(&files.index, &record, files.index_end)?;
    if write_buf.capacity() > RETAIN_CAP {
        *write_buf = Vec::new();
    }
    files.data_end += loc.record_len();
    files.index_end += INDEX_RECORD as u64;
    let entries = {
        let mut index = store.index.write().unwrap_or_else(|e| e.into_inner());
        index.insert(entry.key, loc);
        index.len()
    };
    STORED.fetch_add(1, Relaxed);
    STORED_BYTES.fetch_add(u64::from(loc.len), Relaxed);
    ENTRIES.store(entries as u64, Relaxed);
    DATA_END.store(files.data_end, Relaxed);
    Ok(WriteOutcome::Stored)
}

/// The writer: appends each queued entry not already stored, data record
/// first, then its index record, then makes it visible. Stops cleanly after
/// any write error so late-enqueued entries do not overwrite or spam logs.
fn write(store: &Store, mut files: Files) {
    let mut write_buf = Vec::new();
    loop {
        let entry = {
            let mut queue = store.queue.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if !store.writing.load(Acquire) {
                    return;
                }
                match queue.pop_front() {
                    Some(entry) => break entry,
                    None => queue = store.wake.wait(queue).unwrap_or_else(|e| e.into_inner()),
                }
            }
        };
        match append_entry(store, &mut files, &entry, &mut write_buf) {
            Ok(WriteOutcome::Stored) => {}
            Ok(WriteOutcome::Duplicate) => {
                DUPLICATES.fetch_add(1, Relaxed);
            }
            Ok(WriteOutcome::OverCap) => {
                if !store.full.swap(true, Relaxed) {
                    tracing::debug!(
                        cap_gb = store.cap >> 30,
                        "dstorage store: full (LARP_DSTORAGE_CACHE_GB); nothing more is stored"
                    );
                }
                store.over_cap.fetch_add(1, Relaxed);
            }
            Ok(WriteOutcome::Oversized) => {
                store.dropped.fetch_add(1, Relaxed);
            }
            Err(error) => {
                tracing::warn!(%error, "dstorage store: a write failed; nothing more is stored in this run");
                store.stop_writing();
                return;
            }
        }
    }
}

/// A file the title opened, as the store tells it apart: its path as the
/// title gave it (lower case), its size and its modification time. `slow`:
/// it lives on a drive where archive caching pays ([`seek_penalty`]).
pub(crate) struct FileId {
    path: Box<str>,
    path_hash: u64,
    size: u64,
    time: u64,
    slow: bool,
}

impl FileId {
    pub(super) fn basename(&self) -> Option<&str> {
        self.path.rsplit(['/', '\\']).next().filter(|name| !name.is_empty())
    }

    pub(crate) fn of(path: &str, file: &std::fs::File) -> Option<FileId> {
        let meta = file.metadata().ok()?;
        let path: Box<str> = path.to_lowercase().into();
        Some(FileId {
            path_hash: fnv(path.as_bytes()),
            path,
            size: meta.file_size(),
            time: meta.last_write_time(),
            slow: archive_mode() != Archives::SlowDrives || seek_penalty(file),
        })
    }
}

fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// What decides a request's decoded bytes.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Key([u8; KEY]);

impl Hash for Key {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        for chunk in self.0.chunks_exact(8) {
            state.write_u64(u64::from_le_bytes(chunk.try_into().unwrap_or_default()));
        }
    }
}

impl Key {
    fn of(file: &FileId, request: &Request) -> Key {
        let mut key = [0u8; KEY];
        let decoding = request.options & (ZLIB | BCPACK);
        let intermediate = if decoding & ZLIB != 0 { request.intermediate_size } else { 0 };
        let words = [file.path_hash, file.size, file.time, request.offset];
        for (i, w) in words.iter().enumerate() {
            key[i * 8..i * 8 + 8].copy_from_slice(&w.to_le_bytes());
        }
        let small = [request.source_size, intermediate, request.destination_size, decoding as u32];
        for (i, w) in small.iter().enumerate() {
            key[32 + i * 4..36 + i * 4].copy_from_slice(&w.to_le_bytes());
        }
        Key(key)
    }
}

/// A request the store could serve or keep.
pub(crate) struct Wanted<'a> {
    key: Key,
    file: &'a FileId,
}

/// Which files LARP_DSTORAGE_ARCHIVES caches beyond BCPack.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Archives {
    Off,
    /// `1`: files on drives that report a seek penalty (or cannot say).
    SlowDrives,
    /// `all`: every file, wherever it lives.
    All,
}

fn parse_archives(value: Option<&str>) -> Archives {
    match value.map(str::trim) {
        Some("1") => Archives::SlowDrives,
        Some(v) if v.eq_ignore_ascii_case("all") => Archives::All,
        _ => Archives::Off,
    }
}

pub(super) fn archive_mode() -> Archives {
    static MODE: OnceLock<Archives> = OnceLock::new();
    *MODE.get_or_init(|| parse_archives(std::env::var("LARP_DSTORAGE_ARCHIVES").ok().as_deref()))
}

/// Opt in when random seeks on the source drive cost more than reading
/// the (potentially larger) decoded result from a faster cache drive.
pub(super) fn archives() -> bool {
    archive_mode() != Archives::Off
}

/// Whether the volume that holds `file` (after links and junctions, and
/// for volumes mounted in a folder as well as on a letter) reports a seek
/// penalty, as a hard disk does. Unknown (a network share, a volume over
/// several disks, a failed query) counts as slow. Asked once per volume.
fn seek_penalty(file: &std::fs::File) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{GetFinalPathNameByHandleW, VOLUME_NAME_GUID};
    let mut buf = [0u16; 1024];
    // SAFETY: an open handle and a buffer of the length we pass.
    let n = unsafe {
        GetFinalPathNameByHandleW(file.as_raw_handle(), buf.as_mut_ptr(), buf.len() as u32, VOLUME_NAME_GUID)
    } as usize;
    if n == 0 || n >= buf.len() {
        return true;
    }
    let path = String::from_utf16_lossy(&buf[..n]);
    let Some(volume) = volume_device(&path) else {
        return true;
    };
    static VOLUMES: Mutex<Vec<(Box<str>, bool)>> = Mutex::new(Vec::new());
    let mut volumes = VOLUMES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&(_, slow)) = volumes.iter().find(|(v, _)| v.eq_ignore_ascii_case(volume)) {
        return slow;
    }
    let known = query_seek_penalty(volume);
    let slow = known.unwrap_or(true);
    tracing::info!(
        volume,
        seek_penalty = ?known,
        caching = slow,
        "dstorage store: archive caching for this drive"
    );
    volumes.push((volume.into(), slow));
    slow
}

/// `\\?\Volume{...}` (no trailing separator, as CreateFileW opens a volume)
/// for a final path in volume GUID form; none for anything else.
fn volume_device(final_path: &str) -> Option<&str> {
    let rest = final_path.strip_prefix(r"\\?\Volume{")?;
    let close = rest.find('}')?;
    (close > 0).then(|| &final_path[..r"\\?\Volume{".len() + close + 1])
}

fn query_seek_penalty(volume: &str) -> Option<bool> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::{
        DEVICE_SEEK_PENALTY_DESCRIPTOR, IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_PROPERTY_QUERY,
        StorageDeviceSeekPenaltyProperty,
    };
    let name: Vec<u16> = volume.encode_utf16().chain([0]).collect();
    // SAFETY: a NUL-terminated name; no access rights are needed for the query.
    let device = unsafe {
        CreateFileW(
            name.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if device == INVALID_HANDLE_VALUE {
        return None;
    }
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceSeekPenaltyProperty,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    let mut answer = DEVICE_SEEK_PENALTY_DESCRIPTOR { Version: 0, Size: 0, IncursSeekPenalty: false };
    let mut got = 0u32;
    // SAFETY: input and output buffers of the sizes we pass; the handle is ours.
    let ok = unsafe {
        let ok = DeviceIoControl(
            device,
            IOCTL_STORAGE_QUERY_PROPERTY,
            (&raw const query).cast(),
            size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            (&raw mut answer).cast(),
            size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() as u32,
            &mut got,
            std::ptr::null_mut(),
        );
        CloseHandle(device);
        ok
    };
    (ok != 0 && got as usize >= size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>()).then_some(answer.IncursSeekPenalty)
}

/// Optional aligned source windows for nearby zlib requests on a seek-bound
/// drive. Store them as plain file reads, so no new record format is needed.
fn window_bytes() -> u64 {
    static SIZE: OnceLock<u64> = OnceLock::new();
    *SIZE.get_or_init(|| match std::env::var("LARP_DSTORAGE_READAHEAD_KB").ok().as_deref() {
        Some("64") => 64 << 10,
        Some("128") => 128 << 10,
        Some("256") => 256 << 10,
        _ => 0,
    })
}

static WINDOW_HITS: AtomicU64 = AtomicU64::new(0);
static WINDOW_READS: AtomicU64 = AtomicU64::new(0);

impl<'a> Wanted<'a> {
    /// On a decoded miss, assemble just the requested stream from one or
    /// two windows. A miss when the store is full, an invalid range or a
    /// failed larger read falls back to the normal exact read and recovery.
    pub(super) fn read_ahead(&self, request: &Request) -> Option<(Vec<u8>, Vec<(Wanted<'a>, Kept)>)> {
        let width = window_bytes();
        let n = u64::from(request.source_size);
        let end = request.offset.checked_add(n)?;
        let store = STORE.get()?;
        if request.options != ZLIB || n == 0 || n > width || end > self.file.size
            || request.file_source().is_none() || store.state.load(Acquire) != READY || check()
        {
            return None;
        }
        let mut bytes = Vec::with_capacity(n as usize);
        let mut pending = Vec::new();
        let mut start = request.offset / width * width;
        while start < end {
            let len = width.min(self.file.size - start);
            let window = Request {
                options: 0,
                offset: start,
                source_size: len as u32,
                destination_size: len as u32,
                ..*request
            };
            let wanted = Wanted { key: Key::of(self.file, &window), file: self.file };
            let from = request.offset.saturating_sub(start) as usize;
            let to = len.min(end - start) as usize;
            if let Some(stored) = wanted.get().filter(|s| s.bytes().len() == len as usize) {
                bytes.extend_from_slice(&stored.bytes()[from..to]);
                WINDOW_HITS.fetch_add(1, Relaxed);
            } else {
                if store.full.load(Relaxed) || !store.writing.load(Acquire) {
                    return None;
                }
                let mut data = vec![0; len as usize];
                super::stats::timed(super::Phase::Read, || super::read_archive(&window, &mut data)).ok()?;
                WINDOW_READS.fetch_add(1, Relaxed);
                bytes.extend_from_slice(&data[from..to]);
                if let Some(kept) = wanted.keep(&data) {
                    pending.push((wanted, kept));
                }
            }
            start += len;
        }
        Some((bytes, pending))
    }
}

/// The new requests share the existing byte cap, CRC and bounded writer.
/// Skip large sequential reads and empty requests.
fn archive_candidate(request: &Request) -> bool {
    let len = match request.options {
        0 => request.source_size,
        ZLIB => request.destination_size,
        _ => return false,
    };
    request.source_size != 0 && (1..=(4 << 20)).contains(&len)
}

/// A file request the store can tell apart, while the store is open.
pub(crate) fn wanted<'a>(request: &Request, file: Option<&'a FileId>) -> Option<Wanted<'a>> {
    let archive = archives() && archive_candidate(request) && file.is_some_and(|f| f.slow);
    if request.options & BCPACK == 0 && !archive {
        return None;
    }
    match STORE.get()?.state.load(Acquire) {
        LOADING | READY => {}
        _ => return None,
    }
    if request.options & MEMORY_SOURCE != 0 {
        MEMORY.fetch_add(1, Relaxed);
        return None;
    }
    let Some(file) = file else {
        UNKNOWN_FILE.fetch_add(1, Relaxed);
        return None;
    };
    Some(Wanted {
        key: Key::of(file, request),
        file,
    })
}

/// Per-thread reader handle for cache hits.
struct Reader {
    open: Option<(PathBuf, std::fs::File)>,
}

impl Reader {
    const fn new() -> Self {
        Self { open: None }
    }

    fn file_for(&mut self, path: &Path) -> Option<&std::fs::File> {
        let matches = self.open.as_ref().is_some_and(|(p, _)| p == path);
        if !matches {
            self.open = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .open(path)
                .ok()
                .map(|file| (path.to_path_buf(), file));
        }
        self.open.as_ref().map(|(_, file)| file)
    }
}

thread_local! {
    static READER: RefCell<Reader> = const { RefCell::new(Reader::new()) };
}

/// A stored result read back: the thread-local scratch buffer returned on
/// drop, and the slice of decoded bytes inside it.
pub(crate) struct Stored {
    record: Scratch,
    start: usize,
}

impl Stored {
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.record[self.start..]
    }
}

/// Why a stored result was not served: this thread lacks a data file handle
/// or scratch space, or the record did not check (dropped from the index).
enum Unread {
    NoReader,
    Bad,
}

/// Decoded bytes held for the writer; their room in its queue is given
/// back when they are dropped.
pub(crate) struct Kept {
    data: Vec<u8>,
    store: &'static Store,
}

impl Drop for Kept {
    fn drop(&mut self) {
        let n = self.data.len() as u64;
        // Return the reservation only after freeing the payload. Another
        // producer may claim the entire allowance immediately.
        drop(std::mem::take(&mut self.data));
        self.store.pending.fetch_sub(n, Relaxed);
    }
}

impl Store {
    fn keep(&'static self, bytes: &[u8]) -> Option<Kept> {
        if !self.writing.load(Acquire) {
            return None;
        }
        if self.full.load(Relaxed) {
            self.over_cap.fetch_add(1, Relaxed);
            return None;
        }
        // A rejected reservation must never consume another producer's room.
        let n = bytes.len() as u64;
        let reserved = self.pending.fetch_update(Relaxed, Relaxed, |used| {
            used.checked_add(n).filter(|&total| total <= QUEUE_BYTES)
        });
        if reserved.is_err() {
            self.dropped.fetch_add(1, Relaxed);
            return None;
        }
        // A disk cache is optional. A failed copy allocation must leave
        // the decoded destination and all future reservations usable.
        let mut data = Vec::new();
        if data.try_reserve_exact(bytes.len()).is_err() {
            self.pending.fetch_sub(n, Relaxed);
            self.dropped.fetch_add(1, Relaxed);
            return None;
        }
        data.extend_from_slice(bytes);
        Some(Kept { data, store: self })
    }
}

impl Wanted<'_> {
    /// The stored result, checked, if there is one.
    pub(crate) fn get(&self) -> Option<Stored> {
        let store = STORE.get()?;
        if store.state.load(Acquire) != READY {
            UNREADY.fetch_add(1, Relaxed);
            return None;
        }
        if !archives() || cfg!(feature = "diagnostics") {
            return self.get_from(store);
        }
        static LOOKUPS: AtomicU64 = AtomicU64::new(0);
        let ticket = LOOKUPS.fetch_add(1, Relaxed) + 1;
        let stored = self.get_from(store);
        if ticket.is_multiple_of(4096) {
            // Other readers can finish while this thread reads the record.
            // Sample the number of started lookups after the hit count.
            let hits = HITS.load(Relaxed);
            let lookups = LOOKUPS.load(Relaxed);
            tracing::info!(
                lookups,
                hits,
                bad = BAD.load(Relaxed),
                window_hits = WINDOW_HITS.load(Relaxed),
                window_reads = WINDOW_READS.load(Relaxed),
                mb = DATA_END.load(Relaxed) >> 20,
                "dstorage store: archive cache"
            );
        }
        stored
    }

    fn get_from(&self, store: &Store) -> Option<Stored> {
        let Some(loc) = store.index.read().unwrap_or_else(|e| e.into_inner()).get(&self.key).copied() else {
            MISSES.fetch_add(1, Relaxed);
            return None;
        };
        match self.read(store, loc) {
            Ok(stored) => {
                HITS.fetch_add(1, Relaxed);
                HIT_BYTES.fetch_add(u64::from(loc.len), Relaxed);
                Some(stored)
            }
            Err(Unread::NoReader) => {
                UNREADY.fetch_add(1, Relaxed);
                None
            }
            Err(Unread::Bad) => {
                BAD.fetch_add(1, Relaxed);
                let mut index = store.index.write().unwrap_or_else(|e| e.into_inner());
                if index.get(&self.key) == Some(&loc) {
                    index.remove(&self.key);
                }
                None
            }
        }
    }

    /// Reads and checks the record at `loc`, through this thread's own
    /// handle on the data file and reusable scratch buffer.
    fn read(&self, store: &Store, loc: Loc) -> Result<Stored, Unread> {
        let need = loc.record_len() as usize;
        let record = READER.with(|cell| {
            let mut reader = cell.borrow_mut();
            let file = reader.file_for(&store.data).ok_or(Unread::NoReader)?;
            let mut record = Scratch::read(need).map_err(|_| Unread::NoReader)?;
            read_all_at(file, &mut record, loc.offset).map_err(|_| Unread::Bad)?;
            Ok(record)
        })?;
        let start = RECORD_HEAD + loc.path_len as usize;
        let slice = &record[..];
        let ok = slice[..4] == RECORD_MAGIC.to_le_bytes()
            && slice[4..8] == loc.path_len.to_le_bytes()
            && slice[8..RECORD_HEAD] == self.key.0
            && slice[RECORD_HEAD..start] == *self.file.path.as_bytes()
            && zlib_rs::crc32::crc32(0, &slice[start..]) == loc.crc;
        if ok {
            Ok(Stored { record, start })
        } else {
            Err(Unread::Bad)
        }
    }

    /// A copy of `bytes` for the writer, if its queue has room for them.
    pub(crate) fn keep(&self, bytes: &[u8]) -> Option<Kept> {
        STORE.get()?.keep(bytes)
    }

    /// Hands a request's decoded bytes (its decode and destination done) to
    /// the writer.
    pub(crate) fn put(self, bytes: Kept) {
        let store = bytes.store;
        let entry = Entry {
            key: self.key,
            path: self.file.path.clone(),
            bytes,
        };
        let mut queue = store.queue.lock().unwrap_or_else(|e| e.into_inner());
        if !store.writing.load(Acquire) {
            return;
        }
        queue.push_back(entry);
        drop(queue);
        store.wake.notify_one();
    }

    /// The check's result: the stored bytes against a decode of the same
    /// request (`None`: the decode failed). The first mismatches are said.
    pub(crate) fn checked(&self, request: &Request, stored: &[u8], decoded: Option<&[u8]>) {
        CHECKED.fetch_add(1, Relaxed);
        if decoded == Some(stored) {
            return;
        }
        let n = DIFFERENT.fetch_add(1, Relaxed) + 1;
        if n <= 8 || n.is_power_of_two() {
            let first = decoded.map(|d| d.iter().zip(stored).position(|(a, b)| a != b));
            tracing::warn!(
                mismatches = n,
                path = &*self.file.path,
                offset = request.offset,
                source_size = request.source_size,
                destination_size = request.destination_size,
                options = format_args!("{:#x}", request.options),
                stored = stored.len(),
                decoded = ?decoded.map(<[u8]>::len),
                first_difference = ?first,
                "dstorage store: a stored result differs from its decode"
            );
        }
    }
}

/// The store's line of the diagnostics report.
#[cfg(feature = "diagnostics")]
pub(crate) fn report() {
    let take = |a: &AtomicU64| a.swap(0, Relaxed);
    let store = STORE.get();
    let state = store.map_or("off", |s| match s.state.load(Acquire) {
        LOADING => "being read",
        READY if s.full.load(Relaxed) => "full",
        READY if !s.writing.load(Acquire) => "on, not writing",
        READY => "on",
        _ => "failed",
    });
    let mb = |b: u64| b as f64 / 1e6;
    tracing::debug!(
        "dstorage store ({state}): requests served {} ({:.1} MB), not found {}, bad entries {}, \
         not looked up: memory source {}, store not read yet {}, file not known {}; stored {} ({:.1} MB), \
         already stored {}, not stored: writer's queue full {}, over the cap {}; in the store {} entries, \
         {:.2} GB; checked {}, different {}",
        take(&HITS),
        mb(take(&HIT_BYTES)),
        take(&MISSES),
        take(&BAD),
        take(&MEMORY),
        take(&UNREADY),
        take(&UNKNOWN_FILE),
        take(&STORED),
        mb(take(&STORED_BYTES)),
        take(&DUPLICATES),
        store.map_or(0, |s| take(&s.dropped)),
        store.map_or(0, |s| take(&s.over_cap)),
        ENTRIES.load(Relaxed),
        DATA_END.load(Relaxed) as f64 / 1e9,
        take(&CHECKED),
        take(&DIFFERENT),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::LazyLock;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let n = NEXT.fetch_add(1, Relaxed);
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            let dir = std::env::temp_dir().join(format!(
                "larp-dstorage-store-{label}-{}-{stamp}-{n}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = READER.try_with(|cell| {
                if let Ok(mut reader) = cell.try_borrow_mut()
                    && reader.open.as_ref().is_some_and(|(p, _)| p.starts_with(&self.0))
                {
                    reader.open = None;
                }
            });
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn fake_file(path: &str) -> FileId {
        let lower: Box<str> = path.to_lowercase().into();
        FileId {
            path_hash: fnv(lower.as_bytes()),
            path: lower,
            size: 123_456,
            time: 789_012,
            slow: true,
        }
    }

    fn fake_key(file: &FileId, offset: u64, len: u32) -> Key {
        let req = Request {
            options: BCPACK,
            destination: std::ptr::null_mut(),
            _page_offset: 0,
            destination_size: len,
            source: std::ptr::null(),
            offset,
            source_size: len / 2,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        Key::of(file, &req)
    }

    fn make_entry(file: &FileId, offset: u64, payload: &[u8]) -> Entry {
        static FIXTURE: LazyLock<Store> = LazyLock::new(|| Store::new(Path::new(""), u64::MAX));
        let key = fake_key(file, offset, payload.len() as u32);
        Entry {
            key,
            path: file.path.clone(),
            bytes: FIXTURE.keep(payload).expect("reserve fixture payload"),
        }
    }

    #[test]
    fn startup_failure_drains_queue_and_rejects_delayed_put() {
        static LOCAL: LazyLock<Store> = LazyLock::new(|| Store::new(Path::new(""), u64::MAX));
        let store = &*LOCAL;
        let file = fake_file("textures.rpf");
        let wanted = |offset| Wanted { key: fake_key(&file, offset, 4), file: &file };
        assert_eq!(store.state.load(Acquire), LOADING);

        // Two decodes finish during load. Only one reaches put before startup fails.
        wanted(0).put(store.keep(&[1; 4]).expect("queued"));
        let delayed = store.keep(&[2; 4]).expect("still writing destination");
        assert_eq!(store.queue.lock().unwrap().len(), 1);
        assert_eq!(store.pending.load(Relaxed), 8);

        store.fail_startup();
        assert_eq!(store.state.load(Acquire), FAILED);
        assert!(!store.writing.load(Acquire));
        assert!(store.queue.lock().unwrap().is_empty());
        assert_eq!(store.pending.load(Relaxed), 4);
        assert!(store.keep(&[3; 4]).is_none());

        wanted(4).put(delayed);
        assert!(store.queue.lock().unwrap().is_empty());
        assert_eq!(store.pending.load(Relaxed), 0);
    }

    #[test]
    fn writer_refuses_full_queue_and_full_store_without_charging_bytes() {
        static LOCAL: LazyLock<Store> = LazyLock::new(|| Store::new(Path::new(""), u64::MAX));
        let store = &*LOCAL;
        // Simulate an almost-full queue without allocating 256 MiB.
        store.pending.store(QUEUE_BYTES - 1, Relaxed);
        assert!(store.keep(&[0; 2]).is_none());
        assert_eq!(store.dropped.load(Relaxed), 1);
        assert_eq!(store.pending.load(Relaxed), QUEUE_BYTES - 1);
        let last = store.keep(&[0]).expect("exact fit");
        assert_eq!(store.pending.load(Relaxed), QUEUE_BYTES);
        drop(last);
        assert_eq!(store.pending.fetch_sub(QUEUE_BYTES - 1, Relaxed), QUEUE_BYTES - 1);

        store.full.store(true, Relaxed);
        assert!(store.keep(&[0]).is_none());
        assert_eq!(store.over_cap.load(Relaxed), 1);
        assert_eq!(store.pending.load(Relaxed), 0);
    }

    #[test]
    fn archive_selection_only_accepts_bounded_plain_and_zlib_files() {
        let request = Request {
            options: 0,
            destination: std::ptr::null_mut(),
            _page_offset: 0,
            destination_size: 8192,
            source: std::ptr::null(),
            offset: 123,
            source_size: 4096,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        for options in [0, ZLIB] {
            let file = Request { options, ..request };
            assert!(archive_candidate(&file));
            assert!(!archive_candidate(&Request { source_size: 0, ..file }));
            assert!(!archive_candidate(&Request { options: options | MEMORY_SOURCE, ..file }));
            assert!(!archive_candidate(&Request { options: options | BCPACK, ..file }));
            assert!(!archive_candidate(&Request {
                source_size: (4 << 20) + 1,
                destination_size: (4 << 20) + 1,
                ..file
            }));
        }
        let file = fake_file("G:\\archive.rpf");
        let plain = Key::of(&file, &request);
        let zlib = Key::of(&file, &Request { options: ZLIB, ..request });
        let bc = Key::of(&file, &Request { options: BCPACK, ..request });
        assert!(plain != zlib && zlib != bc && plain != bc);
        assert!(plain != Key::of(&FileId { time: file.time + 1, ..file }, &request));
    }

    // Run in a separate process for each pass: the global store has one
    // writer for its lifetime and the second pass must start with cold RAM.
    #[test]
    fn archive_dispatch_survives_restart() {
        use super::super::{Destination, FILE_VTABLE, File, Instance, Object, execute};
        use std::time::{Duration, Instant};

        const CHILD: &str = "LARP_TEST_ARCHIVE_PASS";
        let Some(pass) = std::env::var_os(CHILD) else {
            let dir = TempDir::new("archive");
            let mut buf = vec![0; zlib_rs::compress_bound(8192)];
            let (compressed, code) = zlib_rs::compress_slice(&mut buf, &[0x53; 8192], Default::default());
            assert_eq!(code, zlib_rs::ReturnCode::Ok);
            std::fs::write(dir.0.join("source.bin"), &*compressed).unwrap();
            let mut windows = vec![0; (64 << 10) - 4];
            windows[16..16 + compressed.len()].copy_from_slice(compressed);
            windows.extend_from_slice(compressed);
            std::fs::write(dir.0.join("windows.bin"), windows).unwrap();
            for pass in ["write", "read", "disabled", "full", "span", "reuse", "drive"] {
                let windows = matches!(pass, "full" | "span" | "reuse");
                let status = std::process::Command::new(std::env::current_exe().unwrap())
                    .current_dir(&dir.0)
                    .arg("archive_dispatch_survives_restart")
                    .env(CHILD, pass)
                    .env(
                        "LARP_DSTORAGE_ARCHIVES",
                        match pass {
                            "disabled" => "0",
                            // Follows the temp folder's drive; checked below.
                            "drive" => "1",
                            _ => "all",
                        },
                    )
                    .env("LARP_DSTORAGE_READAHEAD_KB", if windows { "64" } else { "0" })
                    .env_remove("LARP_DSTORAGE_CACHE_CHECK")
                    .env("LARP_DSTORAGE_CACHE_GB", "1")
                    .env("LARP_INFLATE_CACHE_MB", "64")
                    .status()
                    .unwrap();
                assert!(status.success(), "archive pass {pass}");
            }
            return;
        };
        let wait = |predicate: fn() -> bool| {
            let start = Instant::now();
            while !predicate() {
                assert!(start.elapsed() < Duration::from_secs(10), "store timed out");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let store_dir = std::env::current_dir().unwrap();
        let store_dir = if pass == "drive" { store_dir.join("drive-store") } else { store_dir };
        std::fs::create_dir_all(&store_dir).unwrap();
        open(store_dir);
        wait(|| STORE.get().is_some_and(|s| s.state.load(Acquire) == READY));
        let windows = pass == "full" || pass == "span" || pass == "reuse";
        if pass == "full" || pass == "reuse" {
            // A full store can serve previous windows, but a miss must
            // fall back to an exact read without speculative I/O.
            STORE.get().unwrap().full.store(true, Relaxed);
        }
        let path = if windows { "windows.bin" } else { "source.bin" };
        let input = std::fs::read("source.bin").unwrap();
        let handle = std::fs::File::open(path).unwrap();
        let id = FileId::of(path, &handle);
        let file = Instance {
            base: Object::new("dstorage file", &FILE_VTABLE),
            refs: std::sync::atomic::AtomicU32::new(1),
            state: File::new(handle, id),
        };
        // The second stream spans two windows and ends exactly at EOF.
        // The next process can read the unseen first stream without an HDD read.
        let cases: &[(u64, u64)] = if pass == "full" || pass == "span" {
            &[(ZLIB, (64 << 10) - 4)]
        } else if pass == "reuse" {
            &[(ZLIB, 16), (ZLIB, (64 << 10) - 4), (ZLIB, 16)]
        } else {
            &[(0, 0), (ZLIB, 0), (ZLIB, 0)]
        };
        for &(options, offset) in cases {
            let mut out = [0xa5; 8193];
            let req = Request {
                options,
                destination: out.as_mut_ptr().cast(),
                _page_offset: 0,
                destination_size: out.len() as u32,
                source: std::ptr::from_ref(&file).cast(),
                offset,
                source_size: input.len() as u32,
                intermediate_size: 0,
                tag: 0,
                name: std::ptr::null(),
            };
            execute(&req, Some(&Destination::Title)).unwrap();
            let expected: &[u8] = if options == 0 { &input } else { &[0x53; 8192] };
            assert_eq!(&out[..expected.len()], expected);
            assert!(out[expected.len()..].iter().all(|&v| v == 0xa5));
        }
        if pass == "full" {
            assert_eq!(WINDOW_READS.load(Relaxed), 0);
            assert_eq!(WINDOW_HITS.load(Relaxed), 0);
            assert_eq!(ENTRIES.load(Relaxed), 2);
            return;
        }
        if pass == "span" {
            wait(|| ENTRIES.load(Relaxed) == 4);
            assert_eq!(WINDOW_READS.load(Relaxed), 2);
            assert_eq!(WINDOW_HITS.load(Relaxed), 0);
            return;
        }
        if pass == "reuse" {
            assert_eq!(WINDOW_READS.load(Relaxed), 0);
            assert_eq!(WINDOW_HITS.load(Relaxed), 3);
            return;
        }
        if pass == "drive" {
            // `1` keeps entries only for a drive with a seek penalty.
            let expected = if file.state.id.as_ref().unwrap().slow { 2 } else { 0 };
            assert_eq!(
                file.state.id.as_ref().unwrap().slow,
                seek_penalty(&std::fs::File::open(path).unwrap())
            );
            if expected > 0 {
                wait(|| ENTRIES.load(Relaxed) == 2);
            } else {
                std::thread::sleep(Duration::from_millis(200));
                assert_eq!(ENTRIES.load(Relaxed), 0);
            }
            return;
        }
        if pass == "write" {
            wait(|| ENTRIES.load(Relaxed) == 2);
        }
        // One plain hit and one zlib hit. The second inflate is a RAM hit.
        assert_eq!(HITS.load(Relaxed), if pass == "read" { 2 } else { 0 });
    }

    #[test]
    fn archive_modes_and_volume_paths_parse() {
        assert_eq!(parse_archives(None), Archives::Off);
        assert_eq!(parse_archives(Some("0")), Archives::Off);
        assert_eq!(parse_archives(Some("1")), Archives::SlowDrives);
        assert_eq!(parse_archives(Some(" ALL ")), Archives::All);
        assert_eq!(parse_archives(Some("yes")), Archives::Off);
        let guid = r"\\?\Volume{0e3f6c2a-1b2c-4d5e-8f90-a1b2c3d4e5f6}";
        assert_eq!(volume_device(&format!(r"{guid}\Games\levels.rpf")), Some(guid));
        assert_eq!(volume_device(r"\\?\Volume{}\x"), None);
        assert_eq!(volume_device(r"\\?\Volume{unterminated\x"), None);
        assert_eq!(volume_device(r"\\?\E:\Games\levels.rpf"), None);
        assert_eq!(volume_device(r"\\?\UNC\server\share\x"), None);
        assert_eq!(volume_device(""), None);
    }

    #[test]
    fn cap_parsing_saturates_without_overflow() {
        for archives in [false, true] {
            let default = if archives { ARCHIVE_DEFAULT_CAP_GB } else { DEFAULT_CAP_GB };
            assert_eq!(parse_cap_bytes(None, archives), default << 30);
            assert_eq!(parse_cap_bytes(Some("0"), archives), 0);
            assert_eq!(parse_cap_bytes(Some(" 64 "), archives), 64 << 30);
            assert_eq!(parse_cap_bytes(Some("not-a-number"), archives), default << 30);
            assert_eq!(parse_cap_bytes(Some("18446744073709551615"), archives), u64::MAX);
        }
    }

    #[test]
    fn roundtrip_write_reload_and_read_small_and_large_entries() {
        let dir = TempDir::new("roundtrip");
        let store = Store::new(&dir.0, 64 << 20);
        let mut files = load(&store, &dir.0).expect("load new store");
        let file = fake_file("G:\\data\\textures.rpf");

        let small: Vec<u8> = (0..4096u32).map(|i| (i.wrapping_mul(31) & 0xff) as u8).collect();
        let large: Vec<u8> = (0..(WRITE_MERGE_MAX + 8192))
            .map(|i| ((i * 17 + 3) & 0xff) as u8)
            .collect();

        let e_small = make_entry(&file, 0x1000, &small);
        let e_large = make_entry(&file, 0x2000, &large);
        let mut write_buf = Vec::new();
        assert!(matches!(
            append_entry(&store, &mut files, &e_small, &mut write_buf).expect("write small"),
            WriteOutcome::Stored
        ));
        assert!(matches!(
            append_entry(&store, &mut files, &e_small, &mut write_buf).expect("dup small"),
            WriteOutcome::Duplicate
        ));
        assert!(matches!(
            append_entry(&store, &mut files, &e_large, &mut write_buf).expect("write large"),
            WriteOutcome::Stored
        ));

        let w_small = Wanted { key: e_small.key, file: &file };
        let w_large = Wanted { key: e_large.key, file: &file };
        assert_eq!(w_small.get_from(&store).expect("hit small").bytes(), small.as_slice());
        assert_eq!(w_large.get_from(&store).expect("hit large").bytes(), large.as_slice());

        // Append torn trailing bytes to both files and verify reload truncates cleanly.
        write_all_at(&files.index, &[0xAB; 13], files.index_end).expect("torn index");
        write_all_at(&files.data, &[0xCD; 77], files.data_end).expect("unindexed data");
        let expected_index_end = files.index_end;
        let expected_data_end = files.data_end;
        drop(files);
        READER.with(|c| c.borrow_mut().open = None);

        let reloaded = Store::new(&dir.0, 64 << 20);
        let reloaded_files = load(&reloaded, &dir.0).expect("reload store");
        assert_eq!(reloaded_files.index_end, expected_index_end);
        assert_eq!(reloaded_files.data_end, expected_data_end);
        assert_eq!(w_small.get_from(&reloaded).expect("reloaded small").bytes(), small.as_slice());
        assert_eq!(w_large.get_from(&reloaded).expect("reloaded large").bytes(), large.as_slice());
    }

    #[test]
    fn reader_scratch_buffer_reused_and_outlier_not_retained() {
        let dir = TempDir::new("scratch");
        let store = Store::new(&dir.0, 64 << 20);
        let mut files = load(&store, &dir.0).expect("load store");
        let file = fake_file("G:\\data\\mips.rpf");

        let normal = vec![0x5Au8; 256 << 10];
        let outlier = vec![0xA5u8; RETAIN_CAP + 4096];
        let e_normal = make_entry(&file, 0x100, &normal);
        let e_outlier = make_entry(&file, 0x200, &outlier);
        let mut write_buf = Vec::new();
        append_entry(&store, &mut files, &e_normal, &mut write_buf).expect("write normal");
        append_entry(&store, &mut files, &e_outlier, &mut write_buf).expect("write outlier");

        let w_normal = Wanted { key: e_normal.key, file: &file };
        let first_ptr = {
            let s = w_normal.get_from(&store).expect("first read");
            assert_eq!(s.bytes(), normal.as_slice());
            s.record.as_ptr() as usize
        };
        let second_ptr = {
            let s = w_normal.get_from(&store).expect("second read");
            assert_eq!(s.bytes(), normal.as_slice());
            s.record.as_ptr() as usize
        };
        assert_eq!(first_ptr, second_ptr, "steady-state cache hits must reuse the scratch buffer");

        let w_outlier = Wanted { key: e_outlier.key, file: &file };
        {
            let s = w_outlier.get_from(&store).expect("outlier read");
            assert_eq!(s.bytes(), outlier.as_slice());
            assert!(s.record.len() > RETAIN_CAP);
        }
        // An oversized record must not displace the normal buffer. Archive
        // reads can use that same allocation on the next miss.
        assert_eq!(Scratch::read(4096).unwrap().as_ptr() as usize, first_ptr);
    }

    #[test]
    fn reader_recovers_after_transient_open_failure() {
        let dir = TempDir::new("recover");
        let store = Store::new(&dir.0, 16 << 20);
        let file = fake_file("G:\\data\\transient.rpf");
        let payload = vec![0x33u8; 4096];
        let entry = make_entry(&file, 0x400, &payload);
        let wanted = Wanted { key: entry.key, file: &file };

        // Before `data.bin` exists, `read` returns `NoReader` without permanently
        // poisoning the thread-local reader handle.
        let dummy_loc = Loc {
            offset: HEADER,
            path_len: file.path.len() as u32,
            len: payload.len() as u32,
            crc: zlib_rs::crc32::crc32(0, &payload),
        };
        assert!(matches!(wanted.read(&store, dummy_loc), Err(Unread::NoReader)));

        // Once the store is created, the same thread immediately succeeds.
        let mut files = load(&store, &dir.0).expect("load store");
        let mut write_buf = Vec::new();
        append_entry(&store, &mut files, &entry, &mut write_buf).expect("write entry");
        let stored = wanted.get_from(&store).expect("reader must recover and hit");
        assert_eq!(stored.bytes(), payload.as_slice());
    }

    #[test]
    fn corrupt_record_evicted_without_affecting_other_keys() {
        let dir = TempDir::new("corrupt");
        let store = Store::new(&dir.0, 16 << 20);
        let mut files = load(&store, &dir.0).expect("load store");
        let file = fake_file("G:\\data\\crc.rpf");

        let a = vec![0x11u8; 1024];
        let b = vec![0x22u8; 1024];
        let e_a = make_entry(&file, 0x10, &a);
        let e_b = make_entry(&file, 0x20, &b);
        let mut write_buf = Vec::new();
        append_entry(&store, &mut files, &e_a, &mut write_buf).expect("write a");
        append_entry(&store, &mut files, &e_b, &mut write_buf).expect("write b");

        // Flip one byte inside `a`'s payload.
        let loc_a = store.index.read().unwrap()[&e_a.key];
        let payload_at = loc_a.offset + (RECORD_HEAD + loc_a.path_len as usize) as u64;
        write_all_at(&files.data, &[0xFF], payload_at).expect("corrupt a");

        let w_a = Wanted { key: e_a.key, file: &file };
        let w_b = Wanted { key: e_b.key, file: &file };
        assert!(w_a.get_from(&store).is_none());
        assert!(!store.index.read().unwrap().contains_key(&e_a.key));
        assert_eq!(w_b.get_from(&store).expect("b intact").bytes(), b.as_slice());
    }

    #[test]
    fn warm_store_recovers_damaged_entry_until_decoder_identity_changes() {
        let dir = TempDir::new("warm-recovery");
        let file = fake_file("G:\\data\\warm.rpf");
        let entry = make_entry(&file, 0x100, &[0x42; 64]);
        let wanted = Wanted { key: entry.key, file: &file };
        let reopen = || {
            let store = Store::new(&dir.0, 16 << 20);
            let files = load(&store, &dir.0).expect("open store");
            (store, files)
        };
        let mut buf = Vec::new();
        {
            let (store, mut files) = reopen();
            append_entry(&store, &mut files, &entry, &mut buf).expect("seed entry");
            write_all_at(&files.data, &[0xff], files.data_end - 1).expect("damage payload");
        }
        {
            let (store, mut files) = reopen();
            assert!(store.index.read().unwrap().contains_key(&entry.key));
            assert!(wanted.get_from(&store).is_none());
            assert!(matches!(
                append_entry(&store, &mut files, &entry, &mut buf).expect("replace damaged entry"),
                WriteOutcome::Stored
            ));
        }
        READER.with(|c| c.borrow_mut().open = None);
        {
            let (store, files) = reopen();
            assert_eq!(wanted.get_from(&store).expect("replacement wins").bytes(), &[0x42; 64]);

            // Both files agree with each other but belong to a different decoder.
            let mut stale = identity();
            stale[0] ^= 1;
            for handle in [&files.data, &files.index] {
                write_all_at(handle, &stale, MAGIC.len() as u64).expect("change decoder identity");
            }
        }
        READER.with(|c| c.borrow_mut().open = None);
        let (store, files) = reopen();
        assert!(wanted.get_from(&store).is_none());
        assert_eq!(files.data.metadata().unwrap().len(), HEADER);
        assert_eq!(files.index.metadata().unwrap().len(), HEADER);
    }

    #[test]
    fn streaming_index_load_spans_multiple_chunks() {
        let dir = TempDir::new("chunks");
        let count = INDEX_CHUNK_RECORDS + 37;
        let store = Store::new(&dir.0, 64 << 20);
        let mut files = load(&store, &dir.0).expect("load store");
        let file = fake_file("G:\\data\\many.rpf");
        let mut write_buf = Vec::new();
        let mut keys = Vec::with_capacity(count);
        for i in 0..count {
            let payload = [(i & 0xff) as u8; 64];
            let entry = make_entry(&file, (i as u64) * 64, &payload);
            keys.push(entry.key);
            append_entry(&store, &mut files, &entry, &mut write_buf).expect("write");
        }
        drop(files);
        READER.with(|c| c.borrow_mut().open = None);

        let reloaded = Store::new(&dir.0, 64 << 20);
        let _files = load(&reloaded, &dir.0).expect("reload store");
        assert_eq!(reloaded.index.read().unwrap().len(), count);
        for &idx in &[0, INDEX_CHUNK_RECORDS - 1, INDEX_CHUNK_RECORDS, count - 1] {
            let w = Wanted { key: keys[idx], file: &file };
            let got = w.get_from(&reloaded).expect("entry present");
            assert_eq!(got.bytes(), vec![(idx & 0xff) as u8; 64].as_slice());
        }
    }

}
