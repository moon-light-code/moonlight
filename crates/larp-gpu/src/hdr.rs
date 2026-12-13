//! HDR10 presentation (`LARP_HDR=1` or `hdr = on` in `settings.ini`): queries
//! the host display's HDR luminance via `IDXGIOutput6::GetDesc1` for
//! `XDisplayTryEnableHdrMode` and configures the swap chain color space
//! (`DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020`).
//!
//! Ported from Darner / bandaid (`hdr.rs`, GPL-3.0-or-later).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
    DXGI_FORMAT, DXGI_FORMAT_R10G10B10A2_UNORM,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_HDR_METADATA_HDR10, DXGI_HDR_METADATA_TYPE_HDR10, DXGI_OUTPUT_DESC1,
    IDXGIFactory1, IDXGIOutput6, IDXGISwapChain3, IDXGISwapChain4,
};
use windows::core::Interface;

static HDR_ACTIVE: AtomicBool = AtomicBool::new(false);

/// What the settings ask of HDR10 output: 0 nothing, 1 off, 2 on.
static HDR_ASKED: AtomicU8 = AtomicU8::new(0);
/// The paper white the settings ask for, as an `f32`'s bits; 0 nothing.
static PAPER_WHITE_ASKED: AtomicU32 = AtomicU32::new(0);
/// The peak luminance the settings ask for, as an `f32`'s bits; 0 nothing
/// (the display's own).
static MAX_NITS_ASKED: AtomicU32 = AtomicU32::new(0);

/// The settings' `hdr` row: on, off, or `None` for the layer's default
/// (the variable, else off). The swap chain's colour space is chosen once
/// ([`display_info`]), so it is for the next start.
pub fn ask_hdr(on: Option<bool>) {
    HDR_ASKED.store(
        match on {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        },
        Ordering::Release,
    );
}

/// The settings' `hdr_paper_white` row, in nits; `None` for the default
/// (the variable, else 150). Live: the composer reads it at every present.
pub fn ask_paper_white(nits: Option<f32>) {
    PAPER_WHITE_ASKED.store(asked_bits(nits, PAPER_WHITE_RANGE), Ordering::Release);
}

/// The settings' `hdr_peak_nits` row: the peak luminance the title is told
/// the display has, which its own tone mapping aims at; `None` for the
/// display's own (the variable, else what DXGI reports). Read once
/// ([`display_info`]), so it is for the next start.
pub fn ask_max_nits(nits: Option<f32>) {
    MAX_NITS_ASKED.store(asked_bits(nits, MAX_NITS_RANGE), Ordering::Release);
}

const PAPER_WHITE_RANGE: (f32, f32) = (80.0, 500.0);
const MAX_NITS_RANGE: (f32, f32) = (200.0, 10_000.0);

/// A value asked for as kept in its atomic: within `range`, 0 for none or
/// one that is not a number.
fn asked_bits(nits: Option<f32>, range: (f32, f32)) -> u32 {
    match nits {
        Some(v) if v.is_finite() => v.clamp(range.0, range.1).to_bits(),
        _ => 0,
    }
}

/// What [`asked_bits`] kept.
fn asked_nits(bits: u32) -> Option<f32> {
    (bits != 0).then(|| f32::from_bits(bits))
}

/// A number of nits: what the settings ask (the variable's value where one
/// is set, else the row's), else the variable as read here, as
/// [`hdr_wanted`] decides on and off.
fn nits_wanted(asked: Option<f32>, env: Option<f32>) -> Option<f32> {
    asked.or(env)
}

/// The peak a `LARP_HDR_MAX_NITS` value gives: none for one that is not a
/// number, else the number within 200..=10000.
fn env_max_nits(value: Option<&str>) -> Option<f32> {
    value
        .and_then(|s| s.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .map(|n| n.clamp(MAX_NITS_RANGE.0, MAX_NITS_RANGE.1))
}

/// Whether HDR10 output is on: what the settings ask (0 nothing, 1 off,
/// 2 on), else the variable.
fn hdr_wanted(asked: u8, env_on: bool) -> bool {
    match asked {
        1 => false,
        2 => true,
        _ => env_on,
    }
}

/// Whether HDR10 output was opted in via `LARP_HDR=1` or `settings.ini` (`hdr = on`).
pub fn hdr_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    let env_on = *ON.get_or_init(|| {
        std::env::var("LARP_HDR").is_ok_and(|v| asked_on(&v))
            || std::env::var("DARNER_HDR").is_ok_and(|v| asked_on(&v))
    });
    hdr_wanted(HDR_ASKED.load(Ordering::Acquire), env_on)
}

fn asked_on(value: &str) -> bool {
    matches!(value.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes")
}

/// Whether the swap chain is currently presenting in HDR10 (PQ / BT.2020).
pub fn hdr_active() -> bool {
    HDR_ACTIVE.load(Ordering::Relaxed)
}

/// Status string for the in-game F10 settings menu.
pub fn status() -> String {
    if hdr_active() {
        format!("Active: HDR10 (paper white {:.0} nits).", paper_white())
    } else if hdr_enabled() {
        "Requested, but Windows HDR is off on this display (running SDR).".into()
    } else {
        String::new()
    }
}

/// The paper white a `LARP_HDR_PAPER_WHITE` value gives: 150 for none or
/// one that is not a number, else the number within 80..=500.
fn env_paper_white(value: Option<&str>) -> f32 {
    value
        .and_then(|s| s.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(150.0)
        .clamp(PAPER_WHITE_RANGE.0, PAPER_WHITE_RANGE.1)
}

/// SDR UI paper white brightness in nits on an HDR10 output: the settings'
/// `hdr_paper_white` row, else `LARP_HDR_PAPER_WHITE` (80..=500), else 150.
pub fn paper_white() -> f32 {
    static NITS: OnceLock<f32> = OnceLock::new();
    let env = || {
        *NITS.get_or_init(|| {
            let value = std::env::var("LARP_HDR_PAPER_WHITE").or_else(|_| std::env::var("DARNER_HDR_PAPER_WHITE")).ok();
            env_paper_white(value.as_deref())
        })
    };
    asked_nits(PAPER_WHITE_ASKED.load(Ordering::Acquire)).unwrap_or_else(env)
}

/// SMPTE ST 2084 constants.
const PQ_M1: f64 = 2610.0 / 16384.0;
const PQ_M2: f64 = 2523.0 / 4096.0 * 128.0;
const PQ_C1: f64 = 3424.0 / 4096.0;
const PQ_C2: f64 = 2413.0 / 4096.0 * 32.0;
const PQ_C3: f64 = 2392.0 / 4096.0 * 32.0;

/// Linear BT.709 to linear BT.2020 (rows applied to a column r, g, b).
const P709_TO_P2020: [[f64; 3]; 3] = [
    [0.6274039, 0.3292830, 0.0433131],
    [0.0690973, 0.9195404, 0.0113623],
    [0.0163914, 0.0880133, 0.8955953],
];

/// SMPTE ST 2084 inverse EOTF: nits (0 to 10000) to the 0 to 1 PQ signal.
pub(crate) fn pq_encode(nits: f64) -> f64 {
    let y = if nits.is_finite() { nits.clamp(0.0, 10000.0) / 10000.0 } else { 0.0 };
    let p = y.powf(PQ_M1);
    ((PQ_C1 + PQ_C2 * p) / (1.0 + PQ_C3 * p)).powf(PQ_M2)
}

/// An SDR colour (8-bit, gamma 2.2, BT.709) as an R10G10B10A2 word on an
/// HDR10 output: BT.2020 in PQ, its white at `white` nits.
pub(crate) fn pq_word([r, g, b]: [u8; 3], white: f32) -> u32 {
    let lin = [r, g, b].map(|c| (f64::from(c) / 255.0).powf(2.2));
    let code = |row: &[f64; 3]| {
        let l = row[0] * lin[0] + row[1] * lin[1] + row[2] * lin[2];
        (pq_encode(l * f64::from(white)) * 1023.0).round() as u32
    };
    let [cr, cg, cb] = P709_TO_P2020.each_ref().map(code);
    cr | cg << 10 | cb << 20 | 3 << 30
}

/// The display to go by: the first output (of any card) in HDR, else the first.
fn output_desc() -> Option<DXGI_OUTPUT_DESC1> {
    let mut all = Vec::new();
    // SAFETY: DXGI calls on interfaces we own.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        for a in 0.. {
            let Ok(adapter) = factory.EnumAdapters1(a) else { break };
            for o in 0.. {
                let Ok(output) = adapter.EnumOutputs(o) else { break };
                all.extend(output.cast::<IDXGIOutput6>().ok().and_then(|o6| o6.GetDesc1().ok()));
            }
        }
    }
    // The screen asked for, where one is: its HDR state and luminance are
    // what the title is told.
    let asked = crate::monitor::chosen().and_then(|name| {
        all.iter()
            .position(|d| crate::monitor::named(&d.DeviceName, name))
    });
    let picked = asked.or_else(|| {
        pick_output(&all, |d| {
            d.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020
        })
    })?;
    Some(all[picked])
}

fn pick_output<T>(all: &[T], hdr: impl Fn(&T) -> bool) -> Option<usize> {
    all.iter().position(hdr).or((!all.is_empty()).then_some(0))
}

fn metadata([min, max, max_full]: [f32; 3]) -> DXGI_HDR_METADATA_HDR10 {
    let xy = |x: f64, y: f64| [(x * 50000.0).round() as u16, (y * 50000.0).round() as u16];
    let nits = |n: f32| n.clamp(0.0, 10000.0).round() as u16;
    DXGI_HDR_METADATA_HDR10 {
        RedPrimary: xy(0.708, 0.292),
        GreenPrimary: xy(0.170, 0.797),
        BluePrimary: xy(0.131, 0.046),
        WhitePoint: xy(0.3127, 0.3290),
        MaxMasteringLuminance: max.clamp(0.0, 10000.0).round() as u32,
        MinMasteringLuminance: (min.clamp(0.0, 1.0) * 10000.0).round() as u32,
        MaxContentLightLevel: nits(max),
        MaxFrameAverageLightLevel: nits(max_full),
    }
}

/// Host display HDR luminance `[min, max, max_full_frame]` in nits when
/// HDR10 is opted in and the Windows display is in HDR mode.
pub fn display_info() -> Option<[f32; 3]> {
    static INFO: OnceLock<Option<[f32; 3]>> = OnceLock::new();
    *INFO.get_or_init(|| {
        if !hdr_enabled() {
            return None;
        }
        let Some(d) = output_desc() else {
            tracing::warn!("HDR: could not query DXGI output; falling back to SDR");
            return None;
        };
        tracing::info!(
            asked_by = if HDR_ASKED.load(Ordering::Acquire) == 2 {
                "the settings (the hdr row, or LARP_HDR through it)"
            } else {
                "the variable"
            },
            color_space = d.ColorSpace.0,
            min_nits = d.MinLuminance,
            max_nits = d.MaxLuminance,
            max_full_nits = d.MaxFullFrameLuminance,
            "HDR display output queried via DXGI"
        );
        if d.ColorSpace != DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 {
            tracing::warn!(
                color_space = d.ColorSpace.0,
                "HDR: Windows display is not in HDR mode; falling back to SDR"
            );
            return None;
        }
        let env_max = std::env::var("LARP_HDR_MAX_NITS").or_else(|_| std::env::var("DARNER_HDR_MAX_NITS")).ok();
        let override_max = nits_wanted(
            asked_nits(MAX_NITS_ASKED.load(Ordering::Acquire)),
            env_max_nits(env_max.as_deref()),
        );
        let min = if d.MinLuminance > 0.0 && d.MinLuminance.is_finite() {
            d.MinLuminance
        } else {
            0.001
        };
        let mut max = if d.MaxLuminance > 100.0 && d.MaxLuminance.is_finite() {
            d.MaxLuminance
        } else {
            1000.0
        };
        let mut max_full = if d.MaxFullFrameLuminance > 100.0 && d.MaxFullFrameLuminance.is_finite() {
            d.MaxFullFrameLuminance
        } else {
            max
        };
        if let Some(m) = override_max {
            max = m;
            max_full = max_full.min(m);
        }
        Some([min, max, max_full])
    })
}

/// Configures the swap chain color space for HDR10 when HDR10 is active
/// and the back buffer is 10-bit (`DXGI_FORMAT_R10G10B10A2_UNORM`).
pub(crate) fn apply_swap_chain(swap_chain: &IDXGISwapChain3, format: DXGI_FORMAT) {
    let want_hdr = display_info().is_some() && format == DXGI_FORMAT_R10G10B10A2_UNORM;
    let cs = if want_hdr {
        DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020
    } else {
        DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709
    };
    let ok = unsafe { swap_chain.SetColorSpace1(cs) }.is_ok();
    HDR_ACTIVE.store(want_hdr && ok, Ordering::Relaxed);
    if want_hdr {
        if ok {
            if let (Some(info), Ok(sc4)) = (display_info(), swap_chain.cast::<IDXGISwapChain4>()) {
                let m = metadata(info);
                // SAFETY: our live swap chain; the struct's own bytes (plain integers).
                let set = unsafe {
                    let bytes = std::slice::from_raw_parts(
                        std::ptr::from_ref(&m).cast::<u8>(),
                        std::mem::size_of_val(&m),
                    );
                    sc4.SetHDRMetaData(DXGI_HDR_METADATA_TYPE_HDR10, Some(bytes))
                };
                if let Err(e) = set {
                    tracing::debug!(error = %e, "swap chain: HDR10 metadata not set");
                }
            }
            tracing::info!(
                paper_white = paper_white(),
                "swap chain: HDR10 (DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020) active"
            );
        } else {
            tracing::warn!("swap chain: SetColorSpace1(HDR10) failed; presenting SDR");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pq_ends_and_order() {
        assert!(pq_encode(0.0) < 1e-5);
        assert!((pq_encode(10000.0) - 1.0).abs() < 1e-9);
        let mut last = -1.0;
        for n in [0.0, 0.1, 1.0, 80.0, 203.0, 1000.0, 4000.0, 10000.0] {
            let v = pq_encode(n);
            assert!(v > last);
            last = v;
        }
        assert_eq!(pq_encode(f64::NAN), pq_encode(0.0));
        assert_eq!(pq_encode(20000.0), pq_encode(10000.0));
    }

    #[test]
    fn pq_matches_st_2084() {
        for (nits, code) in [(80.0, 497), (100.0, 520), (203.0, 594), (400.0, 668), (1000.0, 769), (10000.0, 1023)] {
            assert_eq!((pq_encode(nits) * 1023.0).round() as u32, code, "{nits} nits");
        }
    }

    #[test]
    fn panel_white_is_paper_white_and_black_is_black() {
        let white = pq_word([255, 255, 255], 203.0);
        assert_eq!(white >> 30, 3);
        for channel in [white & 1023, (white >> 10) & 1023, (white >> 20) & 1023] {
            assert_eq!(channel, 594);
        }
        assert_eq!(pq_word([0, 0, 0], 203.0), 3 << 30);
    }

    #[test]
    fn an_hdr_display_is_picked_before_the_first() {
        assert_eq!(pick_output(&[false, true, true], |&h| h), Some(1));
        assert_eq!(pick_output(&[false, false], |&h| h), Some(0));
        assert_eq!(pick_output::<bool>(&[], |&h| h), None);
    }

    #[test]
    fn hdr_is_asked_for_by_1_or_on() {
        for v in ["1", "1 ", " 1", "on", "ON", "true"] {
            assert!(asked_on(v), "{v:?} asks for HDR");
        }
        for v in ["", "0", " 0 ", "off", "false"] {
            assert!(!asked_on(v), "{v:?} does not");
        }
    }

    #[test]
    fn the_settings_row_has_the_last_word_on_hdr_and_nothing_asked_leaves_the_variable() {
        assert!(!hdr_wanted(0, false), "off by default");
        assert!(hdr_wanted(0, true));
        assert!(!hdr_wanted(1, true));
        assert!(hdr_wanted(2, false));
    }

    #[test]
    fn on_off_paper_white_and_peak_are_decided_the_same_way() {
        assert_eq!(nits_wanted(Some(203.0), Some(150.0)), Some(203.0));
        assert_eq!(nits_wanted(None, Some(150.0)), Some(150.0));
        assert_eq!(nits_wanted(None, None), None);
        for (asked, env) in [(Some(true), false), (Some(false), true), (None, true), (None, false)] {
            let code = match asked {
                None => 0,
                Some(false) => 1,
                Some(true) => 2,
            };
            let nits = nits_wanted(asked.map(|on| if on { 1.0 } else { 0.0 }), Some(if env { 1.0 } else { 0.0 }));
            assert_eq!(hdr_wanted(code, env), nits == Some(1.0), "asked {asked:?}, variable {env}");
        }
    }

    #[test]
    fn the_peak_variable_is_a_number_within_its_range_or_nothing() {
        assert_eq!(env_max_nits(None), None);
        assert_eq!(env_max_nits(Some("bright")), None);
        assert_eq!(env_max_nits(Some("NaN")), None);
        assert_eq!(env_max_nits(Some(" 1450 ")), Some(1450.0));
        assert_eq!(env_max_nits(Some("50")), Some(200.0));
        assert_eq!(env_max_nits(Some("99999")), Some(10_000.0));
    }

    #[test]
    fn the_hdr_row_is_kept_as_asked_for_the_one_read_at_the_titles_question() {
        ask_hdr(Some(true));
        assert_eq!(HDR_ASKED.load(Ordering::Acquire), 2);
        ask_hdr(Some(false));
        assert_eq!(HDR_ASKED.load(Ordering::Acquire), 1);
        ask_hdr(None);
        assert_eq!(HDR_ASKED.load(Ordering::Acquire), 0);
    }

    #[test]
    fn a_value_asked_for_is_kept_within_its_range_and_none_is_none() {
        assert_eq!(asked_nits(asked_bits(None, PAPER_WHITE_RANGE)), None);
        assert_eq!(asked_nits(asked_bits(Some(f32::NAN), PAPER_WHITE_RANGE)), None);
        assert_eq!(asked_nits(asked_bits(Some(203.0), PAPER_WHITE_RANGE)), Some(203.0));
        assert_eq!(asked_nits(asked_bits(Some(20.0), PAPER_WHITE_RANGE)), Some(80.0));
        assert_eq!(asked_nits(asked_bits(Some(900.0), PAPER_WHITE_RANGE)), Some(500.0));
        assert_eq!(asked_nits(asked_bits(Some(1500.0), MAX_NITS_RANGE)), Some(1500.0));
        assert_eq!(asked_nits(asked_bits(Some(50.0), MAX_NITS_RANGE)), Some(200.0));
        assert_eq!(asked_nits(asked_bits(Some(1e9), MAX_NITS_RANGE)), Some(10_000.0));
    }

    #[test]
    fn the_paper_white_is_150_unless_the_variable_says_a_number() {
        assert_eq!(env_paper_white(None), 150.0);
        assert_eq!(env_paper_white(Some("abc")), 150.0);
        assert_eq!(env_paper_white(Some("NaN")), 150.0);
        assert_eq!(env_paper_white(Some(" 203 ")), 203.0);
        assert_eq!(env_paper_white(Some("50")), 80.0);
        assert_eq!(env_paper_white(Some("2000")), 500.0);
    }
}
