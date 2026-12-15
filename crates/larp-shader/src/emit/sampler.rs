//! Immediate samplers: the console's four sampler words (the GPU's public
//! `SQ_IMG_SAMP_WORD0-3` layout) as a D3D12 static sampler.
//!
//! Word 0: address modes x, y, z (bits 0-8, 3 each), log2 of the maximum
//! anisotropy (9-11), comparison function (12-14), reduction (29-30: 0
//! filtering, 1 minimum, 2 maximum). Word 1: minimum and maximum LOD
//! (0-11, 12-23, unsigned 4.8). Word 2: LOD bias (0-13, signed 5.8),
//! magnification and minification filters (20-21, 22-23: point, linear,
//! anisotropic point, anisotropic linear), mip filter (26-27: none, point,
//! linear). Word 3: border colour (30-31: transparent black, opaque black,
//! opaque white, custom).
//!
//! Comparison is the sampling instruction's, not the sampler's: the console
//! encodes a comparison function in every sampler (D3D's default, less or
//! equal, when unused).

/// A static sampler in D3D12 terms; the integers are the `D3D12_FILTER`,
/// `D3D12_TEXTURE_ADDRESS_MODE`, `D3D12_COMPARISON_FUNC` and
/// `D3D12_STATIC_BORDER_COLOR` values.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StaticSampler {
    pub filter: u32,
    /// U, V, W.
    pub address: [u32; 3],
    pub mip_lod_bias: f32,
    pub max_anisotropy: u32,
    pub comparison: u32,
    pub border: u32,
    pub min_lod: f32,
    pub max_lod: f32,
}

// The floats come from fixed-point fields: never NaN.
impl Eq for StaticSampler {}

impl StaticSampler {
    /// Decodes the four sampler words.
    pub fn from_words(w: [u32; 4]) -> Self {
        let bits = |word: u32, at: u32, n: u32| word >> at & ((1 << n) - 1);
        // wrap, mirror, clamp, mirror once; the half-border modes have no
        // D3D form and become their nearest.
        let address = |m: u32| [1, 2, 3, 5, 3, 5, 4, 5][m as usize];
        let (mag, min, mip) = (bits(w[2], 20, 2), bits(w[2], 22, 2), bits(w[2], 26, 2));
        let reduction = match bits(w[0], 29, 2) {
            1 => 2,
            2 => 3,
            _ => 0,
        };
        let filter = if mag >= 2 || min >= 2 {
            0x55 | reduction << 7
        } else {
            (min & 1) << 4 | (mag & 1) << 2 | u32::from(mip == 2) | reduction << 7
        };
        let lod = |v: u32| v as f32 / 256.0;
        // Without a mip filter the base level is sampled.
        let (min_lod, max_lod) = if mip == 0 {
            (0.0, 0.0)
        } else {
            (lod(bits(w[1], 0, 12)), lod(bits(w[1], 12, 12)))
        };
        StaticSampler {
            filter,
            address: [0, 3, 6].map(|at| address(bits(w[0], at, 3))),
            mip_lod_bias: ((bits(w[2], 0, 14) << 18) as i32 >> 18) as f32 / 256.0,
            max_anisotropy: 1 << bits(w[0], 9, 3).min(4),
            comparison: bits(w[0], 12, 3) + 1,
            // shortcut: a custom border colour (type 3, a table entry) becomes
            // transparent black; upgrade when a title uses one.
            border: bits(w[3], 30, 2) % 3,
            min_lod,
            max_lod,
        }
    }
}

/// What a program's static samplers ask for that the D3D12 static sampler
/// cannot carry exactly. Observation only: it never changes the translation.
///
/// - `custom_border`: a border colour of type 3 (a table entry), which the
///   D3D12 form makes transparent black.
/// - `half_border`: an addressing mode in the half-border family (4-7), which
///   has no D3D form and becomes its nearest.
/// - `aniso_capped`: a maximum anisotropy above 16x (log2 above 4), which the
///   D3D12 form caps at 16x.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SamplerAudit {
    /// Samplers decoded.
    pub samplers: u32,
    /// Samplers with a custom border colour (word 3, type 3).
    pub custom_border: u32,
    /// Samplers with an address axis in the half-border family (modes 4-7).
    pub half_border: u32,
    /// Samplers whose maximum anisotropy is above 16x (log2 above 4).
    pub aniso_capped: u32,
}

impl SamplerAudit {
    /// Classifies the raw sampler words of one translated program.
    pub fn of(words: &[[u32; 4]]) -> Self {
        let bits = |word: u32, at: u32, n: u32| word >> at & ((1 << n) - 1);
        let mut audit = Self::default();
        for &w in words {
            audit.samplers += 1;
            if bits(w[3], 30, 2) == 3 {
                audit.custom_border += 1;
            }
            if bits(w[0], 9, 3) > 4 {
                audit.aniso_capped += 1;
            }
            let address = [bits(w[0], 0, 3), bits(w[0], 3, 3), bits(w[0], 6, 3)];
            if address.iter().any(|&mode| mode >= 4) {
                audit.half_border += 1;
            }
        }
        audit
    }

    /// Whether any sampler asks for something the D3D12 form cannot carry exactly.
    pub fn divergent(&self) -> bool {
        self.custom_border > 0 || self.half_border > 0 || self.aniso_capped > 0
    }
}

#[cfg(test)]
mod tests {
    use super::SamplerAudit;

    /// Word 0: address modes x, y, z (bits 0-8, 3 each) and log2 maximum
    /// anisotropy (bits 9-11), as [`super::StaticSampler::from_words`] reads them.
    fn word0(addr_x: u32, addr_y: u32, addr_z: u32, aniso_log2: u32) -> u32 {
        addr_x | (addr_y << 3) | (addr_z << 6) | (aniso_log2 << 9)
    }

    #[test]
    fn clean_sampler_is_not_divergent() {
        // wrap addressing, 16x anisotropy, transparent-black border.
        let audit = SamplerAudit::of(&[[word0(0, 0, 0, 4), 0, 0, 0]]);
        assert_eq!(audit.samplers, 1);
        assert!(!audit.divergent());
    }

    #[test]
    fn custom_border_colour_is_counted() {
        // border type 3 (custom) in word 3 bits 30-31.
        let audit = SamplerAudit::of(&[[0, 0, 0, 3 << 30]]);
        assert_eq!(audit.custom_border, 1);
        assert!(audit.divergent());
    }

    #[test]
    fn half_border_address_mode_is_counted() {
        // x address mode 4, the first of the half-border family (4-7).
        let audit = SamplerAudit::of(&[[word0(4, 0, 0, 0), 0, 0, 0]]);
        assert_eq!(audit.half_border, 1);
        assert!(audit.divergent());
    }

    #[test]
    fn anisotropy_above_16x_is_counted() {
        // log2 anisotropy 5, above the D3D12 cap of 4 (16x).
        let audit = SamplerAudit::of(&[[word0(0, 0, 0, 5), 0, 0, 0]]);
        assert_eq!(audit.aniso_capped, 1);
        assert!(audit.divergent());
    }

    #[test]
    fn boundary_values_are_not_divergent() {
        // x mode 3 (mirror once, exact), log2 anisotropy 4 (16x, not capped),
        // border type 2 (opaque white, not custom).
        let audit = SamplerAudit::of(&[[word0(3, 0, 0, 4), 0, 0, 2 << 30]]);
        assert!(!audit.divergent());
    }

    #[test]
    fn counts_accumulate_across_samplers() {
        let audit = SamplerAudit::of(&[
            [word0(0, 0, 0, 0), 0, 0, 0],        // clean
            [word0(0, 0, 0, 0), 0, 0, 1 << 30],  // opaque-black border, not custom
            [word0(6, 0, 0, 0), 0, 0, 0],        // x mode 6, half-border family
        ]);
        assert_eq!(audit.samplers, 3);
        assert_eq!(audit.custom_border, 0);
        assert_eq!(audit.half_border, 1);
        assert!(audit.divergent());
    }
}
