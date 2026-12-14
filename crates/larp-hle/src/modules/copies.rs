//! The title's `memcpy`, `memmove` and `memset`: ours under Wine, the
//! host's on Windows.
//!
//! The title imports them from `vcruntime140.dll`, which the host serves
//! (`HostPolicy`). On Windows that is Microsoft's tuned one (AVX, `rep
//! movsb`). Under Wine it is Wine's `ucrtbase.dll`, whose `memmove`
//! (`sse2_memmove`, `copy_fwd15`) moves 16 bytes a step: in 30 s of play
//! (Ryzen 9 5950X, Proton Experimental) it and Wine's `memset` had 3.32 %
//! of the samples on the title's threads, 5.05 % of the process's.
//!
//! Ours, by size, with `W` the vector (32 bytes with AVX2, 16 without):
//! - up to 32 bytes, two loads from the ends that overlap (1, 2, 4, 8 or
//!   16 bytes each), then two stores;
//! - up to `4 W`, two or four vectors from the ends, all loaded before any
//!   is stored;
//! - above, the first and the last vector are loaded, then a loop of four
//!   vectors at a step stores at destinations aligned to `W`, and the first
//!   and last are stored at the end.
//!
//! No `rep movsb` or `rep stosb`: on a Ryzen 9 5950X, which has ERMS and
//! FSRM, the loop was as fast or faster from 4 KiB to 1 MiB (`rep movsb`
//! won only aligned copies of 16 MiB, 19 GB/s to 16), and `rep movsb` to a
//! destination off a 32-byte boundary moved 3 GB/s at every size where the
//! loop moved 15 to 100 (natively, on one core).
//!
//! Each path reads what it copies before any store that could reach it, so
//! `memmove` takes the same paths, the loop running from the end when the
//! destination lies above an overlapping source. The title's `memcpy` is
//! that `memmove`, as Wine's is (its `memcpy` jumps to `sse2_memmove`): a
//! title that copies between overlapping ranges with it keeps working.
//!
//! The set is chosen once, as the imports are bound ([`module`]).
//! `LARP_TITLE_COPIES=host` gives the title the host's under Wine too.

use std::arch::x86_64::{
    __m128i, __m256i, _mm_loadu_si128, _mm_set1_epi8, _mm_storeu_si128, _mm256_loadu_si256,
    _mm256_set1_epi8, _mm256_storeu_si256,
};

use crate::{HleExport, HleModule};

/// A vector of [`Lanes::W`] bytes.
trait Lanes {
    const W: usize;
    type V: Copy;
    /// # Safety
    /// `W` bytes readable at `from`.
    unsafe fn load(from: *const u8) -> Self::V;
    /// # Safety
    /// `W` bytes writable at `to`.
    unsafe fn store(to: *mut u8, v: Self::V);
    /// A store the compiler leaves as it is: a loop of plain stores it may
    /// make a call of the C runtime's `memcpy` or `memset`, Wine's again.
    ///
    /// # Safety
    /// `W` bytes writable at `to`, aligned to `W`.
    unsafe fn put(to: *mut u8, v: Self::V);
    /// # Safety
    /// None beyond the processor having the vector's instructions.
    unsafe fn splat(byte: u8) -> Self::V;
}

/// 16 bytes with SSE2, which every x86-64 processor has.
struct Sse2;

impl Lanes for Sse2 {
    const W: usize = 16;
    type V = __m128i;
    #[inline(always)]
    unsafe fn load(from: *const u8) -> __m128i {
        // SAFETY: as the caller promised.
        unsafe { _mm_loadu_si128(from.cast()) }
    }
    #[inline(always)]
    unsafe fn store(to: *mut u8, v: __m128i) {
        // SAFETY: as the caller promised.
        unsafe { _mm_storeu_si128(to.cast(), v) }
    }
    #[inline(always)]
    unsafe fn put(to: *mut u8, v: __m128i) {
        // SAFETY: as the caller promised.
        unsafe { to.cast::<__m128i>().write_volatile(v) }
    }
    #[inline(always)]
    unsafe fn splat(byte: u8) -> __m128i {
        // SAFETY: SSE2.
        unsafe { _mm_set1_epi8(byte as i8) }
    }
}

/// 32 bytes with AVX2.
struct Avx2;

impl Lanes for Avx2 {
    const W: usize = 32;
    type V = __m256i;
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn load(from: *const u8) -> __m256i {
        // SAFETY: as the caller promised.
        unsafe { _mm256_loadu_si256(from.cast()) }
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn store(to: *mut u8, v: __m256i) {
        // SAFETY: as the caller promised.
        unsafe { _mm256_storeu_si256(to.cast(), v) }
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn put(to: *mut u8, v: __m256i) {
        // SAFETY: as the caller promised.
        unsafe { to.cast::<__m256i>().write_volatile(v) }
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn splat(byte: u8) -> __m256i {
        _mm256_set1_epi8(byte as i8)
    }
}

/// Copies `n` bytes, at most 32, from `from` to `to`: every load before the
/// first store, so the ranges may overlap.
///
/// # Safety
/// `n` bytes readable at `from` and writable at `to`.
#[inline(always)]
unsafe fn copy_short(to: *mut u8, from: *const u8, n: usize) {
    // SAFETY: every access lies in the first `n` bytes at `from` or `to`.
    unsafe {
        if n >= 16 {
            let (a, b) = (Sse2::load(from), Sse2::load(from.add(n - 16)));
            Sse2::store(to, a);
            Sse2::store(to.add(n - 16), b);
        } else if n >= 8 {
            let (a, b) = (
                from.cast::<u64>().read_unaligned(),
                from.add(n - 8).cast::<u64>().read_unaligned(),
            );
            to.cast::<u64>().write_unaligned(a);
            to.add(n - 8).cast::<u64>().write_unaligned(b);
        } else if n >= 4 {
            let (a, b) = (
                from.cast::<u32>().read_unaligned(),
                from.add(n - 4).cast::<u32>().read_unaligned(),
            );
            to.cast::<u32>().write_unaligned(a);
            to.add(n - 4).cast::<u32>().write_unaligned(b);
        } else if n >= 2 {
            let (a, b) = (
                from.cast::<u16>().read_unaligned(),
                from.add(n - 2).cast::<u16>().read_unaligned(),
            );
            to.cast::<u16>().write_unaligned(a);
            to.add(n - 2).cast::<u16>().write_unaligned(b);
        } else if n == 1 {
            *to = *from;
        }
    }
}

/// Copies `n` bytes from `from` to `to`. With `back` the loop runs from the
/// end: a destination above a source it overlaps.
///
/// # Safety
/// `n` bytes readable at `from` and writable at `to`; they may overlap only
/// as `back` says.
#[inline(always)]
unsafe fn copy<L: Lanes>(to: *mut u8, from: *const u8, n: usize, back: bool) {
    let w = L::W;
    // SAFETY: every access lies in the first `n` bytes at `from` or `to`;
    // the loop's stores are at destinations aligned to `W`.
    unsafe {
        if n <= 32 {
            return copy_short(to, from, n);
        }
        if n <= 2 * w {
            let (a, b) = (L::load(from), L::load(from.add(n - w)));
            L::store(to, a);
            L::store(to.add(n - w), b);
            return;
        }
        if n <= 4 * w {
            let (a, b) = (L::load(from), L::load(from.add(w)));
            let (c, d) = (L::load(from.add(n - 2 * w)), L::load(from.add(n - w)));
            L::store(to, a);
            L::store(to.add(w), b);
            L::store(to.add(n - 2 * w), c);
            L::store(to.add(n - w), d);
            return;
        }
        let (first, last) = (L::load(from), L::load(from.add(n - w)));
        // The loop's part, `[start, end)`: whole vectors at aligned
        // destinations; `first` and `last` cover the rest.
        let start = w - (to as usize & (w - 1));
        let end = ((to as usize + n) & !(w - 1)) - to as usize;
        let step = |at: usize| L::put(to.add(at), L::load(from.add(at)));
        if back {
            let mut at = end;
            while at >= start + 4 * w {
                at -= 4 * w;
                let (a, b) = (L::load(from.add(at + 3 * w)), L::load(from.add(at + 2 * w)));
                let (c, d) = (L::load(from.add(at + w)), L::load(from.add(at)));
                L::put(to.add(at + 3 * w), a);
                L::put(to.add(at + 2 * w), b);
                L::put(to.add(at + w), c);
                L::put(to.add(at), d);
            }
            // Fewer than four left.
            if at >= start + 2 * w {
                step(at - w);
                step(at - 2 * w);
                at -= 2 * w;
            }
            if at > start {
                step(at - w);
            }
        } else {
            let mut at = start;
            while at + 4 * w <= end {
                let (a, b) = (L::load(from.add(at)), L::load(from.add(at + w)));
                let (c, d) = (L::load(from.add(at + 2 * w)), L::load(from.add(at + 3 * w)));
                L::put(to.add(at), a);
                L::put(to.add(at + w), b);
                L::put(to.add(at + 2 * w), c);
                L::put(to.add(at + 3 * w), d);
                at += 4 * w;
            }
            if at + 2 * w <= end {
                step(at);
                step(at + w);
                at += 2 * w;
            }
            if at < end {
                step(at);
            }
        }
        L::store(to, first);
        L::store(to.add(n - w), last);
    }
}

/// Fills `n` bytes at `to` with `byte`.
///
/// # Safety
/// `n` bytes writable at `to`.
#[inline(always)]
unsafe fn fill<L: Lanes>(to: *mut u8, byte: u8, n: usize) {
    let w = L::W;
    // SAFETY: every store lies in the first `n` bytes at `to`; the loop's
    // are at destinations aligned to `W`.
    unsafe {
        if n <= 32 {
            let all = u64::from_ne_bytes([byte; 8]);
            if n >= 16 {
                let v = Sse2::splat(byte);
                Sse2::store(to, v);
                Sse2::store(to.add(n - 16), v);
            } else if n >= 8 {
                to.cast::<u64>().write_unaligned(all);
                to.add(n - 8).cast::<u64>().write_unaligned(all);
            } else if n >= 4 {
                to.cast::<u32>().write_unaligned(all as u32);
                to.add(n - 4).cast::<u32>().write_unaligned(all as u32);
            } else if n >= 2 {
                to.cast::<u16>().write_unaligned(all as u16);
                to.add(n - 2).cast::<u16>().write_unaligned(all as u16);
            } else if n == 1 {
                *to = byte;
            }
            return;
        }
        let v = L::splat(byte);
        if n <= 2 * w {
            L::store(to, v);
            L::store(to.add(n - w), v);
            return;
        }
        if n <= 4 * w {
            L::store(to, v);
            L::store(to.add(w), v);
            L::store(to.add(n - 2 * w), v);
            L::store(to.add(n - w), v);
            return;
        }
        L::store(to, v);
        let start = w - (to as usize & (w - 1));
        let end = ((to as usize + n) & !(w - 1)) - to as usize;
        let mut at = start;
        while at + 4 * w <= end {
            L::put(to.add(at), v);
            L::put(to.add(at + w), v);
            L::put(to.add(at + 2 * w), v);
            L::put(to.add(at + 3 * w), v);
            at += 4 * w;
        }
        if at + 2 * w <= end {
            L::put(to.add(at), v);
            L::put(to.add(at + w), v);
            at += 2 * w;
        }
        if at < end {
            L::put(to.add(at), v);
        }
        L::store(to.add(n - w), v);
    }
}

/// `memmove` and `memset` over `$lanes`, in a module `$name`.
macro_rules! entries {
    ($name:ident, $lanes:ident $(, $feature:literal)?) => {
        mod $name {
            use std::ffi::c_void;

            use super::{$lanes, copy, fill};

            /// Also the title's `memcpy`.
            $(#[target_feature(enable = $feature)])?
            pub(super) unsafe extern "system" fn memmove(
                to: *mut c_void,
                from: *const c_void,
                n: usize,
            ) -> *mut c_void {
                // From the end when the destination starts inside the source.
                let back = (to as usize).wrapping_sub(from as usize) < n;
                // SAFETY: the title passes `n` bytes readable at `from` and
                // writable at `to`, as for the C function.
                unsafe { copy::<$lanes>(to.cast(), from.cast(), n, back) };
                to
            }

            $(#[target_feature(enable = $feature)])?
            pub(super) unsafe extern "system" fn memset(
                to: *mut c_void,
                value: i32,
                n: usize,
            ) -> *mut c_void {
                // SAFETY: the title passes `n` bytes writable at `to`, as for
                // the C function, which fills with the value's low byte.
                unsafe { fill::<$lanes>(to.cast(), value as u8, n) };
                to
            }
        }
    };
}

entries!(sse2, Sse2);
entries!(avx2, Avx2, "avx2");

/// The addresses of a set's `memcpy`, `memmove` and `memset`.
macro_rules! set {
    ($name:ident) => {
        [
            $name::memmove as *const () as usize,
            $name::memmove as *const () as usize,
            $name::memset as *const () as usize,
        ]
    };
}

/// The title's copies: ours under Wine unless `LARP_TITLE_COPIES=host`;
/// none, so the host's, otherwise.
fn chosen() -> Option<[usize; 3]> {
    match std::env::var("LARP_TITLE_COPIES").as_deref().map(str::trim) {
        Ok("host") => {
            tracing::info!(
                "title copies: LARP_TITLE_COPIES=host; memcpy, memmove and memset are the host's"
            );
            return None;
        }
        Ok(other) if !other.is_empty() => {
            tracing::warn!("title copies: LARP_TITLE_COPIES={other} is not host; ignored");
        }
        _ => {}
    }
    if !larp_gpu::on_wine() {
        tracing::info!("title copies: memcpy, memmove and memset are the host's (not under Wine)");
        return None;
    }
    let avx2 = std::arch::is_x86_feature_detected!("avx2");
    tracing::info!(
        "title copies: memcpy, memmove and memset are ours, with {} (set LARP_TITLE_COPIES=host for Wine's)",
        if avx2 { "AVX2" } else { "SSE2" }
    );
    Some(if avx2 { set!(avx2) } else { set!(sse2) })
}

pub(crate) fn module() -> HleModule {
    let names = ["memcpy", "memmove", "memset"];
    HleModule {
        name: "copies",
        dlls: &[
            "vcruntime140*",
            "ucrtbase.dll",
            "api-ms-win-crt-private-*",
            "api-ms-win-crt-string-*",
        ],
        exports: chosen()
            .map(|set| {
                names
                    .iter()
                    .zip(set)
                    .map(|(&name, address)| HleExport { name, address })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;

    type Copy = unsafe extern "system" fn(*mut c_void, *const c_void, usize) -> *mut c_void;
    type Fill = unsafe extern "system" fn(*mut c_void, i32, usize) -> *mut c_void;

    /// Every set this processor can run, by name: (`memmove`, `memset`).
    fn sets() -> Vec<(&'static str, Copy, Fill)> {
        let mut sets: Vec<(&'static str, Copy, Fill)> =
            vec![("sse2", super::sse2::memmove, super::sse2::memset)];
        if std::arch::is_x86_feature_detected!("avx2") {
            sets.push(("avx2", super::avx2::memmove, super::avx2::memset));
        } else {
            eprintln!("title copies: no AVX2 here; only the SSE2 set is tested");
        }
        sets
    }

    /// Every size up to 512, then large sizes, odd ones among them.
    fn sizes() -> Vec<usize> {
        let mut sizes: Vec<usize> = (0..=512).collect();
        sizes.extend([
            1000,
            4095,
            4096,
            4097,
            4127,
            65536,
            65543,
            1 << 20,
            (1 << 20) + 13,
        ]);
        sizes
    }

    /// Bytes that differ at every place (and from the guard's).
    fn pattern(len: usize, seed: u32) -> Vec<u8> {
        let mut x = seed.wrapping_mul(2_654_435_761) | 1;
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect()
    }

    /// Misalignments of source and destination for a size: all 32 by 32 to
    /// a little past 4 KiB, four of the source's by all of the
    /// destination's above.
    fn offsets(n: usize) -> Vec<(usize, usize)> {
        let from: Vec<usize> = if n > 4127 {
            vec![0, 1, 17, 31]
        } else {
            (0..32).collect()
        };
        from.iter()
            .flat_map(|&f| (0..32).map(move |t| (f, t)))
            .collect()
    }

    /// Room past each end of a range, which must stay as it was.
    const GUARD: usize = 64;

    /// Whether `got` is `before` with `want` at `at`, byte for byte.
    fn holds(got: &[u8], before: &[u8], at: usize, want: &[u8]) -> bool {
        let end = at + want.len();
        got.len() == before.len()
            && got[..at] == before[..at]
            && got[at..end] == *want
            && got[end..] == before[end..]
    }

    #[test]
    fn copies_match_a_byte_copy_at_every_size_and_misalignment() {
        for (name, memmove, _) in sets() {
            for n in sizes() {
                let src = pattern(n + 2 * GUARD, n as u32);
                let before = pattern(n + 2 * GUARD, !(n as u32));
                let mut dst = before.clone();
                for (f, t) in offsets(n) {
                    dst.copy_from_slice(&before);
                    let (from, to) = (&src[GUARD - f..], &mut dst[GUARD - t..]);
                    // SAFETY: `n` bytes at each, apart.
                    let ret = unsafe { memmove(to.as_mut_ptr().cast(), from.as_ptr().cast(), n) };
                    assert_eq!(ret, to.as_mut_ptr().cast(), "{name}: {n} bytes, return");
                    assert!(
                        holds(&dst, &before, GUARD - t, &src[GUARD - f..GUARD - f + n]),
                        "{name}: {n} bytes from +{f} to +{t}"
                    );
                }
            }
        }
    }

    #[test]
    fn memmove_handles_overlap_both_ways_at_every_small_distance() {
        // Every distance to 64, then farther; above 64 KiB a spread of them.
        let near: Vec<usize> = (1..=64).chain([65, 100, 1000, 4096]).collect();
        let far = [1, 2, 3, 7, 8, 16, 31, 32, 33, 63, 64, 65, 100, 1000, 4096];
        for (name, memmove, _) in sets() {
            for n in sizes() {
                let whole = pattern(n + 2 * GUARD + 32 + 4096, n as u32);
                let mut room = whole.clone();
                // Every misalignment for the short and loop-entry sizes, four above.
                let bases: Vec<usize> = if n <= 160 {
                    (0..32).collect()
                } else {
                    vec![0, 1, 13, 31]
                };
                let distances = if n > 65543 { &far[..] } else { &near[..] };
                for base in bases {
                    for &distance in distances {
                        // Only as much of the room as this case reaches.
                        let len = n + 2 * GUARD + base + distance;
                        let (before, buf) = (&whole[..len], &mut room[..len]);
                        for up in [true, false] {
                            buf.copy_from_slice(before);
                            let (from, to) = if up {
                                (GUARD + base, GUARD + base + distance)
                            } else {
                                (GUARD + base + distance, GUARD + base)
                            };
                            let at = buf.as_mut_ptr();
                            // SAFETY: both ranges inside `buf`.
                            let ret = unsafe { memmove(at.add(to).cast(), at.add(from).cast(), n) };
                            assert_eq!(
                                ret,
                                at.wrapping_add(to).cast(),
                                "{name}: {n} bytes, return"
                            );
                            assert!(
                                holds(buf, before, to, &before[from..from + n]),
                                "{name}: {n} bytes from +{from} to +{to} (distance {distance}, base {base})"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn memset_fills_with_the_low_byte_at_every_size_and_misalignment() {
        let values = [
            0,
            1,
            0x5a,
            0x7f,
            0x80,
            0xff,
            -1,
            -128,
            -255,
            256,
            0x1ab,
            0x1234_5678,
            i32::MIN,
            i32::MAX,
        ];
        for (name, _, memset) in sets() {
            for n in sizes() {
                let before = pattern(n + 2 * GUARD, n as u32);
                let mut dst = before.clone();
                for value in values {
                    let want = vec![value as u8; n];
                    for t in 0..32 {
                        dst.copy_from_slice(&before);
                        let to = &mut dst[GUARD - t..];
                        // SAFETY: `n` bytes at `to`.
                        let ret = unsafe { memset(to.as_mut_ptr().cast(), value, n) };
                        assert_eq!(ret, to.as_mut_ptr().cast(), "{name}: {n} bytes, return");
                        assert!(
                            holds(&dst, &before, GUARD - t, &want),
                            "{name}: {n} bytes of {value:#x} at +{t}"
                        );
                    }
                }
            }
        }
    }
}
