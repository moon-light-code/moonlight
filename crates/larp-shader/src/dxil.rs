//! The DXIL program inside a container's `DXIL` (or `STAT`) part.
//!
//! ```text
//! 0x00  program version u32   (kind << 16 | major << 4 | minor)
//! 0x04  size in dwords u32
//! 0x08  "DXIL"                <- bitcode offset is relative to here
//! 0x0C  dxil version u32
//! 0x10  bitcode offset u32    (16 in standard PC DXIL)
//! 0x14  bitcode size u32
//! ```

use crate::ShaderError;
use crate::dxbc::u32_at;

const LLVM_BITCODE_MAGIC: [u8; 4] = [0x42, 0x43, 0xC0, 0xDE];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShaderKind {
    Pixel,
    Vertex,
    Geometry,
    Hull,
    Domain,
    Compute,
    Library,
    RayGeneration,
    Intersection,
    AnyHit,
    ClosestHit,
    Miss,
    Callable,
    Mesh,
    Amplification,
    Node,
    Unknown(u16),
}

impl ShaderKind {
    fn from_raw(v: u16) -> Self {
        use ShaderKind::*;
        match v {
            0 => Pixel,
            1 => Vertex,
            2 => Geometry,
            3 => Hull,
            4 => Domain,
            5 => Compute,
            6 => Library,
            7 => RayGeneration,
            8 => Intersection,
            9 => AnyHit,
            10 => ClosestHit,
            11 => Miss,
            12 => Callable,
            13 => Mesh,
            14 => Amplification,
            15 => Node,
            other => Unknown(other),
        }
    }
}

#[derive(Debug, Clone)]
pub struct DxilProgram<'a> {
    pub kind: ShaderKind,
    pub shader_model: (u8, u8),
    pub dxil_version: u32,
    /// LLVM bitcode (starts with `BC C0 DE`).
    pub bitcode: &'a [u8],
    /// Bytes between the bitcode header and the bitcode. Empty on PC.
    pub prefix: &'a [u8],
    /// Bytes after the bitcode, up to the program size. Empty on PC.
    pub trailer: &'a [u8],
}

/// Xbox additions recognised around the bitcode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct XboxExtras {
    /// The prefix starts with an `XDAT` table.
    pub xdat: bool,
    /// The trailer contains an `xbop` blob (compiler options).
    pub xbop: bool,
}

impl<'a> DxilProgram<'a> {
    pub fn parse(part: &'a [u8]) -> Result<Self, ShaderError> {
        let version = u32_at(part, 0)?;
        let size = (u32_at(part, 4)? as usize)
            .checked_mul(4)
            .filter(|&s| s <= part.len() && s >= 24)
            .ok_or(ShaderError::Malformed(
                "program size disagrees with part size",
            ))?;
        let part = &part[..size];
        if part.get(8..12) != Some(b"DXIL") {
            return Err(ShaderError::Malformed("missing DXIL magic"));
        }
        let dxil_version = u32_at(part, 12)?;
        let offset = u32_at(part, 16)?;
        let len = u32_at(part, 20)? as usize;
        let start = 8usize
            .checked_add(offset as usize)
            .ok_or(ShaderError::Malformed("bitcode out of bounds"))?;
        if start < 24 {
            return Err(ShaderError::Malformed("bitcode offset too small"));
        }
        let end = start
            .checked_add(len)
            .ok_or(ShaderError::Malformed("bitcode out of bounds"))?;
        let bitcode = part
            .get(start..end)
            .ok_or(ShaderError::Malformed("bitcode out of bounds"))?;
        if bitcode.get(0..4) != Some(&LLVM_BITCODE_MAGIC) {
            return Err(ShaderError::Malformed("bitcode lacks LLVM magic"));
        }
        let prefix = part
            .get(24..start)
            .ok_or(ShaderError::Malformed("bitcode offset too small"))?;
        Ok(DxilProgram {
            kind: ShaderKind::from_raw((version >> 16) as u16),
            shader_model: (((version >> 4) & 0xF) as u8, (version & 0xF) as u8),
            dxil_version,
            bitcode,
            prefix,
            trailer: &part[start + len..],
        })
    }

    /// True for a program laid out exactly like PC DXIL.
    pub fn is_standard_layout(&self) -> bool {
        self.prefix.is_empty() && self.trailer.is_empty()
    }

    pub fn xbox_extras(&self) -> XboxExtras {
        XboxExtras {
            xdat: self.prefix.starts_with(b"XDAT"),
            xbop: self.trailer.windows(4).any(|w| w == b"xbop"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DxilProgram, ShaderKind};
    use crate::ShaderError;

    fn program(offset: u32, bitcode: &[u8], trailer: &[u8]) -> Vec<u8> {
        let start = 8 + offset as usize;
        let mut part = vec![0; start + bitcode.len() + trailer.len()];
        part[0..4].copy_from_slice(&((5 << 16) | (6 << 4) | 6u32).to_le_bytes());
        let size = (part.len() / 4) as u32;
        part[4..8].copy_from_slice(&size.to_le_bytes());
        part[8..12].copy_from_slice(b"DXIL");
        part[12..16].copy_from_slice(&1u32.to_le_bytes());
        part[16..20].copy_from_slice(&offset.to_le_bytes());
        part[20..24].copy_from_slice(&(bitcode.len() as u32).to_le_bytes());
        part[start..start + bitcode.len()].copy_from_slice(bitcode);
        part[start + bitcode.len()..].copy_from_slice(trailer);
        part
    }

    #[test]
    fn parses_standard_dxil_header_and_bitcode() {
        let bytes = program(16, b"BC\xC0\xDE", &[]);
        let parsed = DxilProgram::parse(&bytes).unwrap();
        assert_eq!(parsed.kind, ShaderKind::Compute);
        assert_eq!(parsed.shader_model, (6, 6));
        assert_eq!(parsed.dxil_version, 1);
        assert_eq!(parsed.bitcode, b"BC\xC0\xDE");
        assert!(parsed.is_standard_layout());
        assert_eq!(parsed.xbox_extras(), Default::default());
    }

    #[test]
    fn identifies_xbox_prefix_and_trailer_around_bitcode() {
        let mut part = program(20, b"BC\xC0\xDE", b"xbop");
        part[24..28].copy_from_slice(b"XDAT");
        let parsed = DxilProgram::parse(&part).unwrap();
        assert_eq!(parsed.prefix, b"XDAT");
        assert_eq!(parsed.trailer, b"xbop");
        assert!(parsed.xbox_extras().xdat);
        assert!(parsed.xbox_extras().xbop);
        assert!(!parsed.is_standard_layout());
    }

    #[test]
    fn rejects_truncated_headers_offsets_and_non_bitcode() {
        assert!(matches!(
            DxilProgram::parse(&[0; 23]),
            Err(ShaderError::Malformed(
                "program size disagrees with part size"
            ))
        ));

        let mut short_offset = program(16, b"BC\xC0\xDE", &[]);
        short_offset[16..20].copy_from_slice(&8u32.to_le_bytes());
        assert!(matches!(
            DxilProgram::parse(&short_offset),
            Err(ShaderError::Malformed("bitcode offset too small"))
        ));

        let mut outside = program(16, b"BC\xC0\xDE", &[]);
        outside[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(
            DxilProgram::parse(&outside),
            Err(ShaderError::Malformed("bitcode out of bounds"))
        ));

        let mut wrong_magic = program(16, b"nope", &[]);
        wrong_magic[8..12].copy_from_slice(b"NOPE");
        assert!(matches!(
            DxilProgram::parse(&wrong_magic),
            Err(ShaderError::Malformed("missing DXIL magic"))
        ));
    }
}
