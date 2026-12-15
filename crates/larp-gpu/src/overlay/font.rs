//! The overlay's font: our own glyphs for the printable ASCII characters,
//! five pixels wide and nine high (seven above the baseline, two below
//! it), drawn here by hand. `#` is a pixel set; rows top to bottom, split
//! by `/`. [`glyph`] smooths them to ten by eighteen (Scale2x), which
//! rounds the diagonals.
//!
//! Non-ASCII glyphs (such as Simplified Chinese for the F9/F10 overlays)
//! are rasterized on demand via Windows GDI (`GetGlyphOutlineW`) using
//! Microsoft YaHei / SimHei and cached for the lifetime of the process.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// Glyphs from 0x20 (space) to 0x7E (tilde).
const GLYPHS: [&str; 95] = [
    "...../...../...../...../...../...../...../...../.....", // space
    "..#../..#../..#../..#../..#../...../..#../...../.....", // !
    ".#.#./.#.#./...../...../...../...../...../...../.....", // "
    ".#.#./.#.#./#####/.#.#./#####/.#.#./.#.#./...../.....", // #
    "..#../.####/#.#../.###./..#.#/####./..#../...../.....", // $
    "##.../##..#/...#./..#../.#.../#..##/...##/...../.....", // %
    ".##../#..#./#.#../.#.../#.#.#/#..#./.##.#/...../.....", // &
    "..#../..#../...../...../...../...../...../...../.....", // '
    "...#./..#../.#.../.#.../.#.../..#../...#./...../.....", // (
    ".#.../..#../...#./...#./...#./..#../.#.../...../.....", // )
    "...../..#../#.#.#/.###./#.#.#/..#../...../...../.....", // *
    "...../..#../..#../#####/..#../..#../...../...../.....", // +
    "...../...../...../...../...../..#../..#../.#.../.....", // ,
    "...../...../...../#####/...../...../...../...../.....", // -
    "...../...../...../...../...../...../..#../...../.....", // .
    "...../....#/...#./..#../.#.../#..../...../...../.....", // /
    ".###./#...#/#..##/#.#.#/##..#/#...#/.###./...../.....", // 0
    "..#../.##../..#../..#../..#../..#../.###./...../.....", // 1
    ".###./#...#/....#/...#./..#../.#.../#####/...../.....", // 2
    "#####/...#./..#../...#./....#/#...#/.###./...../.....", // 3
    "...#./..##./.#.#./#..#./#####/...#./...#./...../.....", // 4
    "#####/#..../####./....#/....#/#...#/.###./...../.....", // 5
    "..##./.#.../#..../####./#...#/#...#/.###./...../.....", // 6
    "#####/....#/...#./..#../.#.../.#.../.#.../...../.....", // 7
    ".###./#...#/#...#/.###./#...#/#...#/.###./...../.....", // 8
    ".###./#...#/#...#/.####/....#/...#./.##../...../.....", // 9
    "...../...../..#../...../...../..#../...../...../.....", // :
    "...../...../..#../...../...../..#../.#.../...../.....", // ;
    "...#./..#../.#.../#..../.#.../..#../...#./...../.....", // <
    "...../...../#####/...../#####/...../...../...../.....", // =
    ".#.../..#../...#./....#/...#./..#../.#.../...../.....", // >
    ".###./#...#/....#/...#./..#../...../..#../...../.....", // ?
    ".###./#...#/....#/.##.#/#.#.#/#.#.#/.###./...../.....", // @
    ".###./#...#/#...#/#####/#...#/#...#/#...#/...../.....", // A
    "####./#...#/#...#/####./#...#/#...#/####./...../.....", // B
    ".###./#...#/#..../#..../#..../#...#/.###./...../.....", // C
    "###../#..#./#...#/#...#/#...#/#..#./###../...../.....", // D
    "#####/#..../#..../####./#..../#..../#####/...../.....", // E
    "#####/#..../#..../####./#..../#..../#..../...../.....", // F
    ".###./#...#/#..../#.###/#...#/#...#/.####/...../.....", // G
    "#...#/#...#/#...#/#####/#...#/#...#/#...#/...../.....", // H
    ".###./..#../..#../..#../..#../..#../.###./...../.....", // I
    "..###/...#./...#./...#./...#./#..#./.##../...../.....", // J
    "#...#/#..#./#.#../##.../#.#../#..#./#...#/...../.....", // K
    "#..../#..../#..../#..../#..../#..../#####/...../.....", // L
    "#...#/##.##/#.#.#/#.#.#/#...#/#...#/#...#/...../.....", // M
    "#...#/#...#/##..#/#.#.#/#..##/#...#/#...#/...../.....", // N
    ".###./#...#/#...#/#...#/#...#/#...#/.###./...../.....", // O
    "####./#...#/#...#/####./#..../#..../#..../...../.....", // P
    ".###./#...#/#...#/#...#/#.#.#/#..#./.##.#/...../.....", // Q
    "####./#...#/#...#/####./#.#../#..#./#...#/...../.....", // R
    ".####/#..../#..../.###./....#/....#/####./...../.....", // S
    "#####/..#../..#../..#../..#../..#../..#../...../.....", // T
    "#...#/#...#/#...#/#...#/#...#/#...#/.###./...../.....", // U
    "#...#/#...#/#...#/#...#/#...#/.#.#./..#../...../.....", // V
    "#...#/#...#/#...#/#.#.#/#.#.#/#.#.#/.#.#./...../.....", // W
    "#...#/#...#/.#.#./..#../.#.#./#...#/#...#/...../.....", // X
    "#...#/#...#/#...#/.#.#./..#../..#../..#../...../.....", // Y
    "#####/....#/...#./..#../.#.../#..../#####/...../.....", // Z
    ".###./.#.../.#.../.#.../.#.../.#.../.###./...../.....", // [
    "...../#..../.#.../..#../...#./....#/...../...../.....", // backslash
    ".###./...#./...#./...#./...#./...#./.###./...../.....", // ]
    "..#../.#.#./#...#/...../...../...../...../...../.....", // ^
    "...../...../...../...../...../...../#####/...../.....", // _
    ".#.../..#../...../...../...../...../...../...../.....", // `
    "...../...../.###./....#/.####/#...#/.####/...../.....", // a
    "#..../#..../#.##./##..#/#...#/#...#/####./...../.....", // b
    "...../...../.###./#..../#..../#...#/.###./...../.....", // c
    "....#/....#/.##.#/#..##/#...#/#...#/.####/...../.....", // d
    "...../...../.###./#...#/#####/#..../.###./...../.....", // e
    "..##./.#..#/.#.../###../.#.../.#.../.#.../...../.....", // f
    "...../...../.####/#...#/#...#/#...#/.####/....#/.###.", // g
    "#..../#..../#.##./##..#/#...#/#...#/#...#/...../.....", // h
    "..#../...../.##../..#../..#../..#../.###./...../.....", // i
    "...#./...../..##./...#./...#./...#./...#./#..#./.##..", // j
    "#..../#..../#..#./#.#../##.../#.#../#..#./...../.....", // k
    ".##../..#../..#../..#../..#../..#../.###./...../.....", // l
    "...../...../##.#./#.#.#/#.#.#/#.#.#/#.#.#/...../.....", // m
    "...../...../#.##./##..#/#...#/#...#/#...#/...../.....", // n
    "...../...../.###./#...#/#...#/#...#/.###./...../.....", // o
    "...../...../####./#...#/#...#/#...#/####./#..../#....", // p
    "...../...../.####/#...#/#...#/#...#/.####/....#/....#", // q
    "...../...../#.##./##..#/#..../#..../#..../...../.....", // r
    "...../...../.###./#..../.###./....#/####./...../.....", // s
    ".#.../.#.../###../.#.../.#.../.#..#/..##./...../.....", // t
    "...../...../#...#/#...#/#...#/#..##/.##.#/...../.....", // u
    "...../...../#...#/#...#/#...#/.#.#./..#../...../.....", // v
    "...../...../#...#/#...#/#.#.#/#.#.#/.#.#./...../.....", // w
    "...../...../#...#/.#.#./..#../.#.#./#...#/...../.....", // x
    "...../...../#...#/#...#/#...#/#...#/.####/....#/.###.", // y
    "...../...../#####/...#./..#../.#.../#####/...../.....", // z
    "...#./..#../..#../.#.../..#../..#../...#./...../.....", // {
    "..#../..#../..#../..#../..#../..#../..#../...../.....", // |
    ".#.../..#../..#../...#./..#../..#../.#.../...../.....", // }
    "...../...../.#.../#.#.#/...#./...../...../...../.....", // ~
];

/// A glyph's size before smoothing.
pub(crate) const WIDTH: usize = 5;
pub(crate) const HEIGHT: usize = 9;
const BITMAP_H: usize = 2 * HEIGHT; // 18

/// A rasterized non-ASCII glyph bitmap (`width` x `height` alpha values, 0..=255).
pub(crate) struct GlyphBitmap {
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) alpha: Vec<u8>,
}

/// Grid columns occupied by `c`: `2` for CJK / full-width characters, `1` otherwise.
pub(crate) fn char_columns(c: char) -> u32 {
    let cp = c as u32;
    let wide = matches!(
        cp,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3040..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF01..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x20000..=0x2FFFD
            | 0x30000..=0x3FFFD
    );
    if wide { 2 } else { 1 }
}

/// Visual width of `s` in overlay grid columns.
pub(crate) fn display_width(s: &str) -> usize {
    s.chars().map(|c| char_columns(c) as usize).sum()
}

/// The glyph of `c` as rows of bits (bit 4 the left column), a box for
/// what the font does not have.
fn rows(c: char) -> [u8; HEIGHT] {
    let code = c as u32;
    if !(0x20..0x7F).contains(&code) {
        return [0x1F, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1F, 0, 0];
    }
    let mut out = [0u8; HEIGHT];
    for (row, text) in GLYPHS[(code - 0x20) as usize]
        .split('/')
        .enumerate()
        .take(HEIGHT)
    {
        out[row] = text
            .bytes()
            .fold(0, |bits, b| (bits << 1) | u8::from(b == b'#'));
    }
    out
}

/// The glyph of `c` smoothed to twice its size: `2 * HEIGHT` rows of
/// `2 * WIDTH` pixels, true where set.
pub(crate) fn glyph(c: char) -> [[bool; 2 * WIDTH]; 2 * HEIGHT] {
    let rows = rows(c);
    let at = |x: isize, y: isize| {
        (0..WIDTH as isize).contains(&x)
            && (0..HEIGHT as isize).contains(&y)
            && rows[y as usize] >> (WIDTH as isize - 1 - x) & 1 != 0
    };
    let mut out = [[false; 2 * WIDTH]; 2 * HEIGHT];
    for y in 0..HEIGHT as isize {
        for x in 0..WIDTH as isize {
            // Scale2x: each pixel becomes four, a corner taking the colour
            // of the two neighbours beside it when those agree and the two
            // across disagree.
            let p = at(x, y);
            let (up, left, right, down) = (at(x, y - 1), at(x - 1, y), at(x + 1, y), at(x, y + 1));
            let e0 = if left == up && left != down && up != right {
                up
            } else {
                p
            };
            let e1 = if up == right && up != left && right != down {
                right
            } else {
                p
            };
            let e2 = if down == left && down != right && left != up {
                left
            } else {
                p
            };
            let e3 = if right == down && right != up && down != left {
                down
            } else {
                p
            };
            let (ox, oy) = (2 * x as usize, 2 * y as usize);
            out[oy][ox] = e0;
            out[oy][ox + 1] = e1;
            out[oy + 1][ox] = e2;
            out[oy + 1][ox + 1] = e3;
        }
    }
    out
}

#[cfg(windows)]
mod gdi {
    use std::cell::RefCell;
    use std::ffi::c_void;
    use super::{BITMAP_H, GlyphBitmap, char_columns};

    type Hdc = *mut c_void;
    type Hfont = *mut c_void;
    type Hgdiobj = *mut c_void;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Fixed {
        fract: u16,
        value: i16,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Mat2 {
        e_m11: Fixed,
        e_m12: Fixed,
        e_m21: Fixed,
        e_m22: Fixed,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct GlyphMetrics {
        gm_black_box_x: u32,
        gm_black_box_y: u32,
        gmpt_glyph_origin: Point,
        gm_cell_inc_x: i16,
        gm_cell_inc_y: i16,
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateCompatibleDC(hdc: Hdc) -> Hdc;
        fn DeleteDC(hdc: Hdc) -> i32;
        fn SelectObject(hdc: Hdc, h: Hgdiobj) -> Hgdiobj;
        fn DeleteObject(ho: Hgdiobj) -> i32;
        fn CreateFontW(
            c_height: i32,
            c_width: i32,
            c_escapement: i32,
            c_orientation: i32,
            c_weight: i32,
            b_italic: u32,
            b_underline: u32,
            b_strike_out: u32,
            i_char_set: u32,
            i_out_precision: u32,
            i_clip_precision: u32,
            i_quality: u32,
            i_pitch_and_family: u32,
            psz_face_name: *const u16,
        ) -> Hfont;
        fn GetTextFaceW(hdc: Hdc, c: i32, lp_name: *mut u16) -> i32;
        fn GetGlyphOutlineW(
            hdc: Hdc,
            u_char: u32,
            fu_format: u32,
            lpgm: *mut GlyphMetrics,
            cj_buffer: u32,
            pv_buffer: *mut c_void,
            lpmat2: *const Mat2,
        ) -> u32;
    }

    const GGO_GRAY8_BITMAP: u32 = 6;
    const GDI_ERROR: u32 = 0xFFFF_FFFF;
    const DEFAULT_CHARSET: u32 = 1;
    const ANTIALIASED_QUALITY: u32 = 4;

    /// Thread-affine GDI font handle (held in `thread_local!`, never sent across threads).
    struct GdiFont {
        hdc: Hdc,
        font: Hfont,
        old: Hgdiobj,
    }

    impl Drop for GdiFont {
        fn drop(&mut self) {
            unsafe {
                if !self.hdc.is_null() {
                    if !self.old.is_null() {
                        SelectObject(self.hdc, self.old);
                    }
                    DeleteDC(self.hdc);
                }
                if !self.font.is_null() {
                    DeleteObject(self.font);
                }
            }
        }
    }

    fn create_face(name: &str) -> Hfont {
        let face: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            CreateFontW(
                -17,
                0,
                0,
                0,
                600,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                0,
                0,
                ANTIALIASED_QUALITY,
                0,
                face.as_ptr(),
            )
        }
    }

    fn selected_face_matches(hdc: Hdc, expected: &str) -> bool {
        let mut buf = [0u16; 64];
        let len = unsafe { GetTextFaceW(hdc, buf.len() as i32, buf.as_mut_ptr()) };
        if len <= 0 {
            return false;
        }
        let actual = String::from_utf16_lossy(&buf[..(len as usize - 1).min(buf.len())]);
        actual.eq_ignore_ascii_case(expected)
    }

    impl GdiFont {
        fn new() -> Option<Self> {
            unsafe {
                let hdc = CreateCompatibleDC(std::ptr::null_mut());
                if hdc.is_null() {
                    return None;
                }
                let mut font = create_face("Microsoft YaHei UI");
                if font.is_null() {
                    DeleteDC(hdc);
                    return None;
                }
                let old = SelectObject(hdc, font);
                // CreateFontW rarely returns null because GDI substitutes another face;
                // verify the realized face and fall back to SimHei when YaHei UI is absent.
                if !selected_face_matches(hdc, "Microsoft YaHei UI") {
                    let simhei = create_face("SimHei");
                    if !simhei.is_null() {
                        SelectObject(hdc, simhei);
                        if selected_face_matches(hdc, "SimHei") {
                            DeleteObject(font);
                            font = simhei;
                        } else {
                            SelectObject(hdc, font);
                            DeleteObject(simhei);
                        }
                    }
                }
                Some(Self { hdc, font, old })
            }
        }

        fn rasterize(&self, c: char) -> Option<GlyphBitmap> {
            let cols = char_columns(c);
            // Each overlay grid cell is 12 px wide (10 px glyph + 2 px margin).
            // A 2-column CJK glyph spans both cells plus the 2 px gap between them:
            // 2 * 10 + 2 = 22 px (leaving 1 px padding on each outer edge of the 24 px span).
            let canvas_w: usize = if cols == 2 { 22 } else { 10 };
            let identity = Mat2 {
                e_m11: Fixed { fract: 0, value: 1 },
                e_m12: Fixed { fract: 0, value: 0 },
                e_m21: Fixed { fract: 0, value: 0 },
                e_m22: Fixed { fract: 0, value: 1 },
            };
            let mut gm = GlyphMetrics::default();
            let needed = unsafe {
                GetGlyphOutlineW(
                    self.hdc,
                    c as u32,
                    GGO_GRAY8_BITMAP,
                    &mut gm,
                    0,
                    std::ptr::null_mut(),
                    &identity,
                )
            };
            if needed == GDI_ERROR {
                return None;
            }
            let mut alpha = vec![0u8; canvas_w * BITMAP_H];
            if needed == 0 || gm.gm_black_box_x == 0 || gm.gm_black_box_y == 0 {
                return Some(GlyphBitmap { width: canvas_w, height: BITMAP_H, alpha });
            }
            let mut buf = vec![0u8; needed as usize];
            let written = unsafe {
                GetGlyphOutlineW(
                    self.hdc,
                    c as u32,
                    GGO_GRAY8_BITMAP,
                    &mut gm,
                    needed,
                    buf.as_mut_ptr().cast(),
                    &identity,
                )
            };
            if written == GDI_ERROR {
                return None;
            }
            let bw = gm.gm_black_box_x as usize;
            let bh = gm.gm_black_box_y as usize;
            let stride = (bw + 3) & !3;
            // Align baseline at row 14 (matching the ASCII glyphs' baseline in overlay.rs),
            // and center horizontally in the cell canvas.
            let dst_x0 = (canvas_w as isize - bw as isize) / 2;
            let dst_y0 = 14isize - gm.gmpt_glyph_origin.y as isize;
            for sy in 0..bh {
                let dy = dst_y0 + sy as isize;
                if dy < 0 || dy >= BITMAP_H as isize {
                    continue;
                }
                let row_off = sy * stride;
                for sx in 0..bw {
                    let dx = dst_x0 + sx as isize;
                    if dx < 0 || dx >= canvas_w as isize {
                        continue;
                    }
                    let v = buf.get(row_off + sx).copied().unwrap_or(0).min(64);
                    if v > 0 {
                        let a = ((u16::from(v) * 255 + 32) / 64).min(255) as u8;
                        alpha[dy as usize * canvas_w + dx as usize] = a;
                    }
                }
            }
            Some(GlyphBitmap { width: canvas_w, height: BITMAP_H, alpha })
        }
    }

    thread_local! {
        static FONT: RefCell<Option<Option<GdiFont>>> = const { RefCell::new(None) };
    }

    pub(super) fn rasterize_on_current_thread(c: char) -> Option<GlyphBitmap> {
        FONT.with(|slot| {
            let mut cell = slot.borrow_mut();
            let font = cell.get_or_insert_with(GdiFont::new);
            font.as_ref().and_then(|f| f.rasterize(c))
        })
    }
}

/// Returns a cached rasterized glyph bitmap for a non-ASCII character `c`.
///
/// ASCII callers should use [`glyph`] directly (lock-free Scale2x fast path).
/// GDI rasterization runs on the calling thread outside the cache lock.
pub(crate) fn raster_non_ascii(c: char) -> Option<Arc<GlyphBitmap>> {
    static CACHE: OnceLock<Mutex<HashMap<char, Option<Arc<GlyphBitmap>>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));

    if let Some(existing) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&c) {
        return existing.clone();
    }

    #[cfg(windows)]
    let bmp = gdi::rasterize_on_current_thread(c).map(Arc::new);
    #[cfg(not(windows))]
    let bmp: Option<Arc<GlyphBitmap>> = None;

    cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(c, bmp.clone());
    bmp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn char_columns_and_display_width_handle_ascii_and_cjk() {
        assert_eq!(char_columns('A'), 1);
        assert_eq!(char_columns('显'), 2);
        assert_eq!(display_width("VRAM 12.0 GB"), 12);
        assert_eq!(display_width("显存 12.0 GB"), 12);
    }

    #[cfg(windows)]
    #[test]
    fn cjk_glyphs_rasterize_non_empty_pixels() {
        for c in ['设', '置', '帧', '显', '神', '经'] {
            assert_eq!(char_columns(c), 2);
            let bmp = raster_non_ascii(c).expect("GDI should rasterize CJK glyph on Windows");
            assert_eq!(bmp.width, 22);
            assert_eq!(bmp.height, 18);
            let lit = bmp.alpha.iter().filter(|&&a| a > 0).count();
            assert!(lit > 20, "expected visible pixels for '{c}', got {lit}");
        }
    }
}
