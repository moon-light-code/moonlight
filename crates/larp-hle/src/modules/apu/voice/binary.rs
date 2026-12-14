//! Published v2 catalogues contain the packet map and verified 80 ms intros.
//! Read once on the publisher thread without retaining a second encoded copy.
//! WAVs remain content-addressed. Only the loader thread reads their tails.
use super::{
    Book, Line, Packet,
    files::{self, check},
    stream::Cache,
};
use serde::Deserialize;
use std::{
    collections::HashSet,
    fs::File,
    io::{self, BufReader, Read},
    path::Path,
};

pub(super) const PREFIX: usize = 3840;
const LIMIT: u64 = 2_254_857_830;
const MAX_INTROS: u64 = 1 << 30;

#[derive(Deserialize)]
struct Descriptor {
    version: u32,
    index: Option<String>,
}

struct Input {
    file: BufReader<File>,
    hash: blake3::Hasher,
    left: u64,
}

impl Input {
    fn bytes<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let mut bytes = [0; N];
        self.read(&mut bytes)?;
        Ok(bytes)
    }
    fn read(&mut self, data: &mut [u8]) -> io::Result<()> {
        check(
            data.len() as u64 <= self.left,
            "truncated streaming catalogue",
        )?;
        self.file.read_exact(data)?;
        self.hash.update(data);
        self.left -= data.len() as u64;
        Ok(())
    }
    fn u16(&mut self) -> io::Result<usize> {
        Ok(u16::from_le_bytes(self.bytes()?) as usize)
    }
    fn u32(&mut self) -> io::Result<usize> {
        Ok(u32::from_le_bytes(self.bytes()?) as usize)
    }
}

fn id_hex(bytes: [u8; 12]) -> [u8; 24] {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut id = [0; 24];
    for (out, b) in id.chunks_exact_mut(2).zip(bytes) {
        out[0] = HEX[usize::from(b >> 4)];
        out[1] = HEX[usize::from(b & 15)];
    }
    id
}

pub(super) fn open(dir: &Path, json: &[u8]) -> io::Result<Option<Book>> {
    let descriptor: Descriptor = serde_json::from_slice(json)?;
    if descriptor.version != 2 {
        return Ok(None);
    }
    let name = descriptor.index.unwrap_or_default();
    let expected = blake3::Hash::from_hex(&name)
        .map_err(|_| io::Error::other("invalid streaming catalogue id"))?;
    check(
        expected.to_hex().as_str() == name,
        "noncanonical streaming catalogue id",
    )?;
    let file = files::open(&dir.join("indices").join(format!("{name}.bin")))?;
    let meta = file.metadata()?;
    check(
        meta.is_file() && (16..=LIMIT).contains(&meta.len()),
        "invalid streaming index size",
    )?;
    let mut input = Input {
        file: BufReader::with_capacity(256 << 10, file),
        hash: blake3::Hasher::new(),
        left: meta.len(),
    };
    check(&input.bytes::<8>()? == b"VODKAV02", "bad voice index magic")?;
    let count = input.u32()?;
    let mut packets_left = input.u32()?;
    check(
        (1..=200_000).contains(&count)
            && (count..=32_000_000).contains(&packets_left)
            && packets_left as u64 <= count as u64 * files::MAX_PACKETS as u64,
        "bad catalogue counts",
    )?;
    // Each line contributes 56 fixed bytes, each packet 34. Only whole
    // PCM16 samples can occupy the rest. Reserve that budget before parsing
    // any intro so a malformed line cannot consume the next line's header.
    let fixed = count as u64 * 56 + packets_left as u64 * 34;
    let mut intro_bytes = input
        .left
        .checked_sub(fixed)
        .ok_or_else(|| io::Error::other("short voice index"))?;
    check(
        intro_bytes.is_multiple_of(2)
            && intro_bytes <= MAX_INTROS.min(count as u64 * 2 * PREFIX as u64),
        "bad index extent",
    )?;
    let cache = Cache::new(dir)?;
    let mut seen = HashSet::with_capacity(count);
    let mut lines = Vec::with_capacity(count);
    let mut encoded = Vec::new();
    let mut pcm = [0i16; PREFIX];
    for remaining in (0..count).rev() {
        let id = id_hex(input.bytes()?);
        check(seen.insert(id), "duplicate voice id")?;
        let samples = input.u32()?;
        let skip = input.u16()?;
        let n = input.u16()?;
        let flags = input.u32()?;
        let take = input.bytes::<32>()?;
        let has = flags & 2 != 0;
        check(
            matches!(flags, 0..=3 | 7) && (take != [0; 32]) == has,
            "invalid voice flags",
        )?;
        files::extent(samples, skip, n)?;
        check(
            packets_left >= n + remaining
                && (packets_left - n) as u64 <= remaining as u64 * files::MAX_PACKETS as u64,
            "inconsistent voice packet count",
        )?;
        packets_left -= n;
        encoded.resize(34 * n, 0);
        input.read(&mut encoded)?;
        let mut packets = Vec::with_capacity(n);
        let mut total = 0;
        for row in encoded.as_chunks::<34>().0 {
            let frames = u16::from_le_bytes([row[32], row[33]]) as usize;
            files::packet_frames(frames)?;
            let mut hash = [0; 32];
            hash.copy_from_slice(&row[..32]);
            packets.push(Packet { hash, frames });
            total += frames;
        }
        check(total >= samples + skip, "truncated voice sequence")?;
        let clip = if has {
            let len = samples.min(PREFIX);
            intro_bytes = intro_bytes
                .checked_sub(2 * len as u64)
                .ok_or_else(|| io::Error::other("truncated voice prefix"))?;
            encoded.resize(len * 2, 0);
            input.read(&mut encoded)?;
            for (dst, bytes) in pcm.iter_mut().zip(encoded.as_chunks::<2>().0) {
                *dst = i16::from_le_bytes(*bytes);
            }
            Some(cache.clip(
                blake3::Hash::from_bytes(take).to_hex().as_str(),
                samples,
                &pcm[..len],
            )?)
        } else {
            None
        };
        lines.push(Line {
            scene: flags & 1 != 0,
            id,
            packets,
            skip,
            end: skip + samples,
            stats: Default::default(),
            samples: None,
            clip,
        });
    }
    check(
        packets_left == 0
            && intro_bytes == 0
            && input.left == 0
            && input.file.read(&mut [0])? == 0
            && input.hash.finalize() == expected,
        "voice index length or checksum",
    )?;
    let mut book = Book::new(lines);
    book.3 = Some(cache);
    Ok(Some(book))
}

// A snapshot is an optional accelerator for the editable v1 table. It
// must never shadow a newer edit, or prevent recovery from a torn cache.
pub(super) fn cached(dir: &Path, json: &[u8]) -> Option<Book> {
    let marker = files::read(&dir.join("stream.json"), 1024).ok()?;
    let meta: serde_json::Value = serde_json::from_slice(&marker).ok()?;
    if meta["source"].as_str()? != blake3::hash(json).to_hex().as_str() {
        return None;
    }
    match open(dir, &marker) {
        Ok(book) => book,
        Err(error) => {
            tracing::warn!(%error, "invalid streaming snapshot, loading editable voice table");
            None
        }
    }
}

#[cfg(test)]
mod tests;
