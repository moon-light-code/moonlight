//! The DXBC container: a header, then a table of FourCC-tagged parts.
//!
//! ```text
//! 0x00  "DXBC"
//! 0x04  digest[16]
//! 0x14  version major u16, minor u16
//! 0x18  total size u32
//! 0x1C  part count u32
//! 0x20  part offsets u32[count]
//! part: fourcc[4], size u32, data[size]
//! ```

use crate::ShaderError;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct FourCC(pub [u8; 4]);

impl FourCC {
    pub const DXIL: FourCC = FourCC(*b"DXIL");
    pub const STAT: FourCC = FourCC(*b"STAT");
    pub const RTS0: FourCC = FourCC(*b"RTS0");
    pub const PSV0: FourCC = FourCC(*b"PSV0");
    pub const ISG1: FourCC = FourCC(*b"ISG1");
    pub const OSG1: FourCC = FourCC(*b"OSG1");
    /// Per-primitive outputs of a mesh shader.
    pub const PSG1: FourCC = FourCC(*b"PSG1");
    pub const SFI0: FourCC = FourCC(*b"SFI0");
    pub const HASH: FourCC = FourCC(*b"HASH");
    pub const ILDB: FourCC = FourCC(*b"ILDB");
    pub const ILDN: FourCC = FourCC(*b"ILDN");
}

impl std::fmt::Debug for FourCC {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self)
    }
}

impl std::fmt::Display for FourCC {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for &b in &self.0 {
            let c = if b.is_ascii_graphic() { b as char } else { '.' };
            write!(f, "{c}")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Part<'a> {
    pub fourcc: FourCC,
    /// Offset of the part header within the container.
    pub offset: usize,
    pub data: &'a [u8],
}

#[derive(Debug, Clone)]
pub struct Container<'a> {
    pub digest: [u8; 16],
    pub version: (u16, u16),
    /// The header's total size, checked against the data: the container is
    /// exactly this many bytes, whatever follows it.
    pub size: usize,
    pub parts: Vec<Part<'a>>,
    /// The container's bytes (`size` of them): what the hash a program is known by is taken
    /// of.
    pub raw: &'a [u8],
}

const HEADER_SIZE: usize = 0x20;
const MAX_PARTS: usize = 256;

impl<'a> Container<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, ShaderError> {
        if data.len() < HEADER_SIZE || &data[0..4] != b"DXBC" {
            return Err(ShaderError::NotDxbc);
        }
        let digest = data[4..20].try_into().expect("16 bytes");
        let version = (u16_at(data, 0x14)?, u16_at(data, 0x16)?);
        let total = u32_at(data, 0x18)? as usize;
        if total > data.len() || total < HEADER_SIZE {
            return Err(ShaderError::Malformed("container size disagrees with data"));
        }
        let data = &data[..total];
        let count = u32_at(data, 0x1C)? as usize;
        if count > MAX_PARTS {
            return Err(ShaderError::Malformed("implausible part count"));
        }
        let table_end = HEADER_SIZE
            .checked_add(
                count
                    .checked_mul(4)
                    .ok_or(ShaderError::Malformed("part table size overflow"))?,
            )
            .ok_or(ShaderError::Malformed("part table size overflow"))?;
        if table_end > data.len() {
            return Err(ShaderError::Malformed("part table out of bounds"));
        }
        let mut parts = Vec::with_capacity(count);
        for i in 0..count {
            let offset = u32_at(data, HEADER_SIZE + 4 * i)? as usize;
            if offset < table_end {
                return Err(ShaderError::Malformed("part overlaps container header"));
            }
            let header_end = offset
                .checked_add(8)
                .ok_or(ShaderError::Malformed("part header out of bounds"))?;
            let header = data
                .get(offset..header_end)
                .ok_or(ShaderError::Malformed("part header out of bounds"))?;
            let fourcc = FourCC(header[..4].try_into().expect("4 bytes"));
            let size = u32::from_le_bytes(header[4..8].try_into().expect("4 bytes")) as usize;
            let end = header_end
                .checked_add(size)
                .ok_or(ShaderError::Malformed("part data out of bounds"))?;
            let body = data
                .get(header_end..end)
                .ok_or(ShaderError::Malformed("part data out of bounds"))?;
            parts.push(Part {
                fourcc,
                offset,
                data: body,
            });
        }
        Ok(Container {
            digest,
            version,
            size: total,
            parts,
            raw: data,
        })
    }

    pub fn part(&self, fourcc: FourCC) -> Option<&Part<'a>> {
        self.parts.iter().find(|p| p.fourcc == fourcc)
    }
}

pub(crate) fn u16_at(data: &[u8], at: usize) -> Result<u16, ShaderError> {
    data.get(at..at + 2)
        .map(|b| u16::from_le_bytes(b.try_into().expect("2 bytes")))
        .ok_or(ShaderError::Malformed("truncated"))
}

pub(crate) fn u32_at(data: &[u8], at: usize) -> Result<u32, ShaderError> {
    data.get(at..at + 4)
        .map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes")))
        .ok_or(ShaderError::Malformed("truncated"))
}

pub(crate) fn u64_at(data: &[u8], at: usize) -> Result<u64, ShaderError> {
    data.get(at..at + 8)
        .map(|b| u64::from_le_bytes(b.try_into().expect("8 bytes")))
        .ok_or(ShaderError::Malformed("truncated"))
}

#[cfg(test)]
mod tests {
    use super::{Container, FourCC, HEADER_SIZE};
    use crate::ShaderError;

    fn container(part_offset: u32) -> Vec<u8> {
        let mut data = vec![0; HEADER_SIZE + 4 + 12];
        data[..4].copy_from_slice(b"DXBC");
        let len = data.len() as u32;
        data[0x18..0x1c].copy_from_slice(&len.to_le_bytes());
        data[0x1c..0x20].copy_from_slice(&1u32.to_le_bytes());
        data[HEADER_SIZE..HEADER_SIZE + 4].copy_from_slice(&part_offset.to_le_bytes());
        let offset = part_offset as usize;
        if offset >= HEADER_SIZE + 4 && offset + 12 <= data.len() {
            data[offset..offset + 4].copy_from_slice(b"DXIL");
            data[offset + 4..offset + 8].copy_from_slice(&4u32.to_le_bytes());
            data[offset + 8..offset + 12].copy_from_slice(b"test");
        }
        data
    }

    #[test]
    fn parses_parts_after_the_offset_table() {
        let data = container((HEADER_SIZE + 4) as u32);
        let parsed = Container::parse(&data).unwrap();
        assert_eq!(parsed.parts.len(), 1);
        assert_eq!(parsed.parts[0].fourcc, FourCC::DXIL);
        assert_eq!(parsed.parts[0].data, b"test");
    }

    #[test]
    fn rejects_part_offsets_into_the_header_or_offset_table() {
        for offset in [0, HEADER_SIZE as u32, (HEADER_SIZE + 3) as u32] {
            assert!(matches!(
                Container::parse(&container(offset)),
                Err(ShaderError::Malformed("part overlaps container header"))
            ));
        }
    }

    #[test]
    fn rejects_a_truncated_part_header() {
        let data = container(45);
        assert!(matches!(
            Container::parse(&data),
            Err(ShaderError::Malformed("part header out of bounds"))
        ));
    }
}
