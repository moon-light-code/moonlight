//! AVX2 `memmove` and `memset` for the title's C runtime imports.
//!
//! Standalone (core only), so the same file is tested natively.
//! Every size class loads all the source bytes it needs before its first store,
//! so any overlap is safe. Larger copies choose their direction by overlap.
//! The binary is built for x86-64-v3 (`linux/build.sh`, `scripts/build-release.ps1`),
//! so AVX2 is always there. The functions are compiled for it explicitly,
//! which also holds when the crate is built without that flag.

use core::arch::x86_64::*;

#[inline(always)]
unsafe fn ld(p: *const u8) -> __m256i {
    unsafe { _mm256_loadu_si256(p.cast()) }
}

#[inline(always)]
unsafe fn st(p: *mut u8, v: __m256i) {
    unsafe { _mm256_storeu_si256(p.cast(), v) }
}

#[inline(always)]
unsafe fn st_aligned(p: *mut u8, v: __m256i) {
    unsafe { _mm256_store_si256(p.cast(), v) }
}

/// Copies up to 32 bytes; every load comes before the first store.
#[inline(always)]
unsafe fn small_move(d: *mut u8, s: *const u8, n: usize) {
    unsafe {
        if n >= 16 {
            let a = _mm_loadu_si128(s.cast());
            let b = _mm_loadu_si128(s.add(n - 16).cast());
            _mm_storeu_si128(d.cast(), a);
            _mm_storeu_si128(d.add(n - 16).cast(), b);
        } else if n >= 8 {
            let a = s.cast::<u64>().read_unaligned();
            let b = s.add(n - 8).cast::<u64>().read_unaligned();
            d.cast::<u64>().write_unaligned(a);
            d.add(n - 8).cast::<u64>().write_unaligned(b);
        } else if n >= 4 {
            let a = s.cast::<u32>().read_unaligned();
            let b = s.add(n - 4).cast::<u32>().read_unaligned();
            d.cast::<u32>().write_unaligned(a);
            d.add(n - 4).cast::<u32>().write_unaligned(b);
        } else if n > 0 {
            let a = *s;
            let b = *s.add(n / 2);
            let c = *s.add(n - 1);
            *d = a;
            *d.add(n / 2) = b;
            *d.add(n - 1) = c;
        }
    }
}

/// `memmove`: `n` bytes from `s` to `d`, the regions may overlap.
///
/// # Safety
/// `s` readable and `d` writable for `n` bytes.
#[target_feature(enable = "avx2")]
pub unsafe fn move_bytes(d: *mut u8, s: *const u8, n: usize) {
    unsafe {
        if n <= 32 {
            return small_move(d, s, n);
        }
        if n <= 64 {
            let a = ld(s);
            let b = ld(s.add(n - 32));
            st(d, a);
            st(d.add(n - 32), b);
            return;
        }
        if n <= 128 {
            let a = ld(s);
            let b = ld(s.add(32));
            let c = ld(s.add(n - 64));
            let e = ld(s.add(n - 32));
            st(d, a);
            st(d.add(32), b);
            st(d.add(n - 64), c);
            st(d.add(n - 32), e);
            return;
        }
        // Source bytes the edge stores take, read before any store.
        let head = ld(s);
        let tail = ld(s.add(n - 32));
        if (d as usize).wrapping_sub(s as usize) >= n {
            // Forward: `d` is below `s` or past the source, so a store never
            // lands on source bytes not yet read.
            let skip = 32 - (d as usize & 31);
            let (mut dp, mut sp) = (d.add(skip), s.add(skip));
            let end = d.add(n - 32);
            while dp.add(128) <= end {
                let a = ld(sp);
                let b = ld(sp.add(32));
                let c = ld(sp.add(64));
                let e = ld(sp.add(96));
                st_aligned(dp, a);
                st_aligned(dp.add(32), b);
                st_aligned(dp.add(64), c);
                st_aligned(dp.add(96), e);
                dp = dp.add(128);
                sp = sp.add(128);
            }
            while dp < end {
                let a = ld(sp);
                st_aligned(dp, a);
                dp = dp.add(32);
                sp = sp.add(32);
            }
            st(end, tail);
            st(d, head);
        } else {
            // Backward: `d` is above `s` within the source; copy from the end.
            let end_d = d.add(n - 32);
            let lim = (end_d as usize) & !31;
            let back = end_d as usize - lim;
            let (mut dp, mut sp) = (lim as *mut u8, s.add(n - 32 - back));
            // Aligned blocks down to the last one that starts at or above `d`;
            // the head store covers what is left below it (under 32 bytes).
            while dp as usize >= d as usize + 96 {
                let a = ld(sp);
                let b = ld(sp.sub(32));
                let c = ld(sp.sub(64));
                let e = ld(sp.sub(96));
                st_aligned(dp, a);
                st_aligned(dp.sub(32), b);
                st_aligned(dp.sub(64), c);
                st_aligned(dp.sub(96), e);
                dp = dp.wrapping_sub(128);
                sp = sp.wrapping_sub(128);
            }
            while dp as usize >= d as usize {
                let a = ld(sp);
                st_aligned(dp, a);
                dp = dp.wrapping_sub(32);
                sp = sp.wrapping_sub(32);
            }
            st(end_d, tail);
            st(d, head);
        }
    }
}

/// `memset`: `n` bytes at `d` set to `c`.
///
/// # Safety
/// `d` writable for `n` bytes.
#[target_feature(enable = "avx2")]
pub unsafe fn set_bytes(d: *mut u8, c: u8, n: usize) {
    unsafe {
        if n < 32 {
            let w = u64::from(c) * 0x0101_0101_0101_0101;
            if n >= 16 {
                let v = _mm_set1_epi8(c as i8);
                _mm_storeu_si128(d.cast(), v);
                _mm_storeu_si128(d.add(n - 16).cast(), v);
            } else if n >= 8 {
                d.cast::<u64>().write_unaligned(w);
                d.add(n - 8).cast::<u64>().write_unaligned(w);
            } else if n >= 4 {
                d.cast::<u32>().write_unaligned(w as u32);
                d.add(n - 4).cast::<u32>().write_unaligned(w as u32);
            } else if n > 0 {
                *d = c;
                *d.add(n / 2) = c;
                *d.add(n - 1) = c;
            }
            return;
        }
        let v = _mm256_set1_epi8(c as i8);
        st(d, v);
        st(d.add(n - 32), v);
        if n <= 64 {
            return;
        }
        let mut dp = (d as usize + 32) & !31;
        let end = d as usize + n - 32;
        while dp + 128 <= end {
            let p = dp as *mut u8;
            st_aligned(p, v);
            st_aligned(p.add(32), v);
            st_aligned(p.add(64), v);
            st_aligned(p.add(96), v);
            dp += 128;
        }
        while dp < end {
            st_aligned(dp as *mut u8, v);
            dp += 32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: usize = 1200;

    fn pattern() -> Vec<u8> {
        (0..ROOM).map(|i| (i * 131 + 7) as u8).collect()
    }

    fn avx2() -> bool {
        std::arch::is_x86_feature_detected!("avx2")
    }

    /// Every size across the size classes and the aligned loops, at every
    /// alignment of source and destination, both overlap directions and
    /// disjoint buffers, against `copy_within` and with the bytes around the
    /// destination left alone.
    #[test]
    fn move_bytes_matches_copy_within() {
        if !avx2() {
            return;
        }
        let sizes = (0..=300).chain([383, 384, 385, 511, 512, 513, 640, 1000]);
        for n in sizes {
            for s_off in 0..32 {
                for shift in [-200isize, -97, -33, -32, -31, -1, 0, 1, 31, 32, 33, 97, 200, 500] {
                    let s_at = 300 + s_off;
                    let d_at = s_at as isize + shift;
                    if d_at < 0 || d_at as usize + n > ROOM || s_at + n > ROOM {
                        continue;
                    }
                    let d_at = d_at as usize;
                    let mut got = pattern();
                    let mut want = got.clone();
                    want.copy_within(s_at..s_at + n, d_at);
                    let base = got.as_mut_ptr();
                    unsafe { move_bytes(base.add(d_at), base.add(s_at), n) };
                    assert!(got == want, "n {n} src {s_at} dst {d_at}");
                }
            }
        }
    }

    #[test]
    fn move_bytes_between_disjoint_buffers() {
        if !avx2() {
            return;
        }
        let src = pattern();
        for n in [0, 1, 33, 129, 1000] {
            for d_off in 0..32 {
                let mut dst = vec![0xAAu8; ROOM];
                unsafe { move_bytes(dst.as_mut_ptr().add(d_off), src.as_ptr().add(3), n) };
                assert!(dst[..d_off].iter().all(|&b| b == 0xAA), "n {n} dst {d_off}: below");
                assert_eq!(&dst[d_off..d_off + n], &src[3..3 + n], "n {n} dst {d_off}");
                assert!(dst[d_off + n..].iter().all(|&b| b == 0xAA), "n {n} dst {d_off}: above");
            }
        }
    }

    #[test]
    fn set_bytes_fills_exactly_the_range() {
        if !avx2() {
            return;
        }
        for n in (0..=300).chain([511, 512, 513, 1000]) {
            for d_off in 0..32 {
                if d_off + n > ROOM {
                    continue;
                }
                let mut got = pattern();
                let mut want = got.clone();
                want[d_off..d_off + n].fill(0x5C);
                unsafe { set_bytes(got.as_mut_ptr().add(d_off), 0x5C, n) };
                assert!(got == want, "n {n} dst {d_off}");
            }
        }
    }
}
