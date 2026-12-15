//! Raw byte offsets of PE32+ header fields, for code that patches images.
//!
//! All offsets are relative to the start of the structure named in the
//! constant's prefix. They follow the published PE/COFF specification.

/// Offset of `e_lfanew` (u32) in the DOS header.
pub const DOS_E_LFANEW: usize = 0x3C;

/// Size of the `PE\0\0` signature that precedes the file header.
pub const NT_SIGNATURE_SIZE: usize = 4;
/// Size of `IMAGE_FILE_HEADER`.
pub const FILE_HEADER_SIZE: usize = 20;

/// `IMAGE_FILE_HEADER::Characteristics` (u16).
pub const FILE_HEADER_CHARACTERISTICS: usize = 18;

/// `IMAGE_OPTIONAL_HEADER64::AddressOfEntryPoint` (u32).
pub const OPT_ADDRESS_OF_ENTRY_POINT: usize = 16;
/// `IMAGE_OPTIONAL_HEADER64::CheckSum` (u32).
pub const OPT_CHECKSUM: usize = 64;
/// `IMAGE_OPTIONAL_HEADER64::DllCharacteristics` (u16).
pub const OPT_DLL_CHARACTERISTICS: usize = 70;
/// `IMAGE_OPTIONAL_HEADER64::NumberOfRvaAndSizes` (u32).
pub const OPT_NUMBER_OF_RVA_AND_SIZES: usize = 108;
/// First `IMAGE_DATA_DIRECTORY` entry (each is `{ rva: u32, size: u32 }`).
pub const OPT_DATA_DIRECTORY: usize = 112;
/// Size of one `IMAGE_DATA_DIRECTORY`.
pub const DATA_DIRECTORY_SIZE: usize = 8;

/// `IMAGE_TLS_DIRECTORY64::AddressOfCallBacks` (u64 VA).
pub const TLS64_ADDRESS_OF_CALLBACKS: usize = 24;

/// Data directory indices.
pub mod dir {
    pub const IMPORT: usize = 1;
    pub const EXCEPTION: usize = 3;
    pub const BASERELOC: usize = 5;
    pub const LOAD_CONFIG: usize = 10;
    pub const BOUND_IMPORT: usize = 11;
    pub const IAT: usize = 12;
}

/// `IMAGE_FILE_HEADER::Characteristics` flags.
pub mod file_flags {
    pub const RELOCS_STRIPPED: u16 = 0x0001;
    pub const DLL: u16 = 0x2000;
}

/// `IMAGE_OPTIONAL_HEADER64::DllCharacteristics` flags.
pub mod dll_flags {
    pub const HIGH_ENTROPY_VA: u16 = 0x0020;
    pub const DYNAMIC_BASE: u16 = 0x0040;
    pub const FORCE_INTEGRITY: u16 = 0x0080;
    pub const NX_COMPAT: u16 = 0x0100;
    pub const APPCONTAINER: u16 = 0x1000;
    pub const GUARD_CF: u16 = 0x4000;
}

/// `IMAGE_OPTIONAL_HEADER64::Subsystem` values.
pub mod subsystem {
    pub const WINDOWS_GUI: u16 = 2;
    pub const WINDOWS_CUI: u16 = 3;
    pub const XBOX: u16 = 14;
    pub const XBOX_CODE_CATALOG: u16 = 17;
}

/// Offset of the optional header from the start of the file.
pub fn optional_header_offset(data: &[u8]) -> Option<usize> {
    let lfanew = read_u32(data, DOS_E_LFANEW)? as usize;
    lfanew.checked_add(NT_SIGNATURE_SIZE + FILE_HEADER_SIZE)
}

/// Offset of the file header from the start of the file.
pub fn file_header_offset(data: &[u8]) -> Option<usize> {
    let lfanew = read_u32(data, DOS_E_LFANEW)? as usize;
    lfanew.checked_add(NT_SIGNATURE_SIZE)
}

/// Offset of data directory `index` from the start of the file.
pub fn data_directory_offset(data: &[u8], index: usize) -> Option<usize> {
    let opt = optional_header_offset(data)?;
    let count = read_u32(data, opt.checked_add(OPT_NUMBER_OF_RVA_AND_SIZES)?)? as usize;
    if index >= count {
        return None;
    }
    opt.checked_add(OPT_DATA_DIRECTORY)?
        .checked_add(index.checked_mul(DATA_DIRECTORY_SIZE)?)
}

pub fn read_u32(data: &[u8], at: usize) -> Option<u32> {
    let end = at.checked_add(4)?;
    Some(u32::from_le_bytes(data.get(at..end)?.try_into().ok()?))
}

pub fn read_u64(data: &[u8], at: usize) -> Option<u64> {
    let end = at.checked_add(8)?;
    Some(u64::from_le_bytes(data.get(at..end)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Headers only: `e_lfanew` and a count of data directories.
    fn headers(lfanew: u32, directories: u32) -> Vec<u8> {
        let mut data = vec![0u8; 0x400];
        data[DOS_E_LFANEW..DOS_E_LFANEW + 4].copy_from_slice(&lfanew.to_le_bytes());
        if let Some(at) = optional_header_offset(&data)
            .map(|opt| opt + OPT_NUMBER_OF_RVA_AND_SIZES)
            .filter(|at| at + 4 <= data.len())
        {
            data[at..at + 4].copy_from_slice(&directories.to_le_bytes());
        }
        data
    }

    #[test]
    fn reads_stop_at_the_end_of_the_data() {
        let data = [1, 2, 3, 4, 5, 6, 7, 8, 9];
        assert_eq!(read_u32(&data, 0), Some(0x0403_0201));
        assert_eq!(read_u32(&data, 5), Some(0x0908_0706));
        assert_eq!(read_u32(&data, 6), None);
        assert_eq!(read_u32(&data, usize::MAX), None);
        assert_eq!(read_u64(&data, 1), Some(0x0908_0706_0504_0302));
        assert_eq!(read_u64(&data, 2), None);
        assert_eq!(read_u64(&data, usize::MAX - 3), None);
    }

    #[test]
    fn header_offsets_follow_e_lfanew() {
        let data = headers(0x80, 16);
        assert_eq!(file_header_offset(&data), Some(0x84));
        assert_eq!(optional_header_offset(&data), Some(0x98));
        assert_eq!(file_header_offset(&data[..0x3F]), None);
        assert_eq!(optional_header_offset(&[]), None);
    }

    #[test]
    fn a_data_directory_is_found_only_below_the_recorded_count() {
        let data = headers(0x80, 12);
        assert_eq!(data_directory_offset(&data, 0), Some(0x98 + 112));
        assert_eq!(
            data_directory_offset(&data, dir::BOUND_IMPORT),
            Some(0x98 + 112 + 11 * 8)
        );
        assert_eq!(data_directory_offset(&data, dir::IAT), None);
        assert_eq!(data_directory_offset(&headers(0x80, 0), 0), None);
        // The count itself lies past the end of the file.
        assert_eq!(data_directory_offset(&headers(0x3F0, 16), 0), None);
        assert_eq!(data_directory_offset(&headers(u32::MAX, 16), 0), None);
        assert_eq!(
            data_directory_offset(&headers(0x80, u32::MAX), usize::MAX),
            None
        );
    }
}
