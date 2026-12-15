use object::LittleEndian as LE;
use object::Object;
use object::pe::{self, ImageNtHeaders64};
use object::read::pe::{
    ExportTarget, ImageNtHeaders, ImageOptionalHeader, Import, ImportTable, ImportThunkList,
    PeFile64,
};

use crate::layout::{self, dir};
use crate::{MACHINE_AMD64, PeError};

/// Everything we need to know about a PE32+ image, extracted in one pass.
#[derive(Debug, Clone)]
pub struct ImageInfo {
    pub machine: u16,
    /// `IMAGE_FILE_HEADER::Characteristics`.
    pub characteristics: u16,
    pub timestamp: u32,
    pub subsystem: u16,
    /// `IMAGE_OPTIONAL_HEADER64::DllCharacteristics`.
    pub dll_characteristics: u16,
    pub image_base: u64,
    pub size_of_image: u32,
    pub entry_rva: u32,
    pub stack_reserve: u64,
    pub stack_commit: u64,
    pub sections: Vec<SectionInfo>,
    pub imports: Vec<ImportModule>,
    pub delay_imports: Vec<ImportModule>,
    pub exports: Vec<ExportInfo>,
    pub tls: Option<TlsInfo>,
    pub has_relocations: bool,
    pub has_exception_table: bool,
    pub has_load_config: bool,
    pub codeview: Option<CodeViewInfo>,
}

#[derive(Debug, Clone)]
pub struct SectionInfo {
    pub name: String,
    pub rva: u32,
    pub virtual_size: u32,
    pub file_offset: u32,
    pub file_size: u32,
    pub characteristics: u32,
}

/// One imported DLL and the functions taken from it.
#[derive(Debug, Clone)]
pub struct ImportModule {
    /// DLL name exactly as written in the image (case preserved).
    pub dll: String,
    pub entries: Vec<ImportEntry>,
}

#[derive(Debug, Clone)]
pub struct ImportEntry {
    pub symbol: ImportSymbol,
    /// RVA of the 8-byte IAT slot the loader must fill in.
    pub iat_slot_rva: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ImportSymbol {
    Name { hint: u16, name: String },
    Ordinal(u16),
}

impl std::fmt::Display for ImportSymbol {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImportSymbol::Name { name, .. } => f.write_str(name),
            ImportSymbol::Ordinal(o) => write!(f, "#{o}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExportInfo {
    pub name: Option<String>,
    pub ordinal: u16,
    /// `None` for forwarded exports.
    pub rva: Option<u32>,
    /// `"dll.name"` or `"dll.#ordinal"` for forwarded exports.
    pub forward: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TlsInfo {
    /// RVA of `IMAGE_TLS_DIRECTORY64`.
    pub directory_rva: u32,
    /// VA (at the preferred base) of the callback array, 0 if none.
    pub callbacks_va: u64,
    /// Callback RVAs, in call order.
    pub callback_rvas: Vec<u32>,
}

/// CodeView (RSDS) record: identifies the exact build that produced an image.
#[derive(Debug, Clone)]
pub struct CodeViewInfo {
    pub pdb_path: String,
    pub guid: [u8; 16],
    pub age: u32,
}

impl CodeViewInfo {
    /// The key symbol servers use: GUID (Windows byte order) + age.
    pub fn symbol_key(&self) -> String {
        let g = &self.guid;
        let d1 = u32::from_le_bytes([g[0], g[1], g[2], g[3]]);
        let d2 = u16::from_le_bytes([g[4], g[5]]);
        let d3 = u16::from_le_bytes([g[6], g[7]]);
        let mut s = format!("{d1:08X}{d2:04X}{d3:04X}");
        for b in &g[8..] {
            s.push_str(&format!("{b:02X}"));
        }
        s.push_str(&format!("{:X}", self.age));
        s
    }
}

/// Upper bound on TLS callbacks we are willing to walk (defends against garbage).
const MAX_TLS_CALLBACKS: usize = 1024;

impl ImageInfo {
    /// Parses a complete PE32+ x86-64 image from its file bytes.
    pub fn parse(data: &[u8]) -> Result<Self, PeError> {
        let kind = object::FileKind::parse(data)?;
        if kind != object::FileKind::Pe64 {
            return Err(PeError::Unsupported(format!(
                "expected PE32+, found {kind:?}"
            )));
        }
        let file = PeFile64::parse(data)?;
        let nt = file.nt_headers();
        let fh = nt.file_header();
        let opt = nt.optional_header();

        let machine = fh.machine.get(LE).0;
        if machine != MACHINE_AMD64 {
            return Err(PeError::Unsupported(format!(
                "machine 0x{machine:04x} is not AMD64"
            )));
        }

        let sections = file
            .section_table()
            .iter()
            .map(|s| SectionInfo {
                name: String::from_utf8_lossy(s.raw_name()).into_owned(),
                rva: s.virtual_address.get(LE),
                virtual_size: s.virtual_size.get(LE),
                file_offset: s.pointer_to_raw_data.get(LE),
                file_size: s.size_of_raw_data.get(LE),
                characteristics: s.characteristics.get(LE).0,
            })
            .collect();

        let dir_present = |index: usize| {
            file.data_directory(index)
                .is_some_and(|d| d.virtual_address.get(LE) != 0 && d.size.get(LE) != 0)
        };

        let imports = match file.import_table()? {
            Some(table) => parse_imports(&table, opt.size_of_image())?,
            None => Vec::new(),
        };
        let delay_imports = parse_delay_imports(&file, opt.size_of_image())?;
        let exports = parse_exports(&file)?;
        let tls = parse_tls(&file, data, opt.image_base(), opt.size_of_image())?;
        let codeview = file.pdb_info()?.map(|cv| CodeViewInfo {
            pdb_path: String::from_utf8_lossy(cv.path()).into_owned(),
            guid: cv.guid(),
            age: cv.age(),
        });

        Ok(ImageInfo {
            machine,
            characteristics: fh.characteristics.get(LE).0,
            timestamp: fh.time_date_stamp.get(LE),
            subsystem: opt.subsystem().0,
            dll_characteristics: opt.dll_characteristics().0,
            image_base: opt.image_base(),
            size_of_image: opt.size_of_image(),
            entry_rva: opt.address_of_entry_point(),
            stack_reserve: opt.size_of_stack_reserve(),
            stack_commit: opt.size_of_stack_commit(),
            sections,
            imports,
            delay_imports,
            exports,
            tls,
            has_relocations: dir_present(dir::BASERELOC)
                && !has_flag(
                    fh.characteristics.get(LE).0,
                    layout::file_flags::RELOCS_STRIPPED,
                ),
            has_exception_table: dir_present(dir::EXCEPTION),
            has_load_config: dir_present(dir::LOAD_CONFIG),
            codeview,
        })
    }

    pub fn is_dll(&self) -> bool {
        has_flag(self.characteristics, layout::file_flags::DLL)
    }

    /// Maps an RVA to an offset in the file, if it is backed by file data.
    pub fn rva_to_file_offset(&self, rva: u32) -> Option<u32> {
        self.sections.iter().find_map(|s| {
            let delta = rva.checked_sub(s.rva)?;
            // Raw data may be padded past the virtual size; that padding is
            // not part of the section in memory.
            let backed = match s.virtual_size {
                0 => s.file_size,
                vs => vs.min(s.file_size),
            };
            // Header values are untrusted: an offset near 4 GiB overflows.
            (delta < backed).then(|| s.file_offset.checked_add(delta))?
        })
    }

    pub fn import_count(&self) -> usize {
        self.imports.iter().map(|m| m.entries.len()).sum()
    }

    pub fn subsystem_name(&self) -> &'static str {
        use layout::subsystem::*;
        match self.subsystem {
            WINDOWS_GUI => "windows-gui",
            WINDOWS_CUI => "windows-cui",
            XBOX => "xbox",
            XBOX_CODE_CATALOG => "xbox-code-catalog",
            _ => "other",
        }
    }
}

fn has_flag(value: u16, flag: u16) -> bool {
    value & flag != 0
}

fn utf8(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn convert_import(import: Import<'_>) -> ImportSymbol {
    match import {
        Import::Ordinal(o) => ImportSymbol::Ordinal(o),
        Import::Name(hint, name) => ImportSymbol::Name {
            hint,
            name: utf8(name),
        },
    }
}

fn parse_imports(
    table: &ImportTable<'_>,
    size_of_image: u32,
) -> Result<Vec<ImportModule>, PeError> {
    let mut modules = Vec::new();
    let mut descriptors = table.descriptors()?;
    while let Some(desc) = descriptors.next()? {
        let iat_rva = desc.first_thunk.get(LE);
        // Prefer the unbound name table; fall back to the IAT for old linkers.
        let int_rva = match desc.original_first_thunk.get(LE) {
            0 => iat_rva,
            rva => rva,
        };
        modules.push(ImportModule {
            dll: utf8(table.name(desc.name.get(LE))?),
            entries: entries(table.thunks(int_rva)?, iat_rva, size_of_image, |t| {
                table.import::<ImageNtHeaders64>(t)
            })?,
        });
    }
    Ok(modules)
}

fn parse_delay_imports(
    file: &PeFile64<'_>,
    size_of_image: u32,
) -> Result<Vec<ImportModule>, PeError> {
    let Some(table) = file.delay_load_import_table()? else {
        return Ok(Vec::new());
    };
    let mut modules = Vec::new();
    let mut descriptors = table.descriptors()?;
    while let Some(desc) = descriptors.next()? {
        modules.push(ImportModule {
            dll: utf8(table.name(desc.dll_name_rva.get(LE))?),
            entries: entries(
                table.thunks(desc.import_name_table_rva.get(LE))?,
                desc.import_address_table_rva.get(LE),
                size_of_image,
                |t| table.import::<ImageNtHeaders64>(t),
            )?,
        });
    }
    Ok(modules)
}

/// Pairs each name-table entry with its IAT slot. The IAT RVA is not checked
/// by `object`, so every slot is checked to lie inside the image here.
fn entries<'data>(
    mut thunks: ImportThunkList<'data>,
    iat_rva: u32,
    size_of_image: u32,
    import: impl Fn(pe::ImageThunkData64) -> object::read::Result<Import<'data>>,
) -> Result<Vec<ImportEntry>, PeError> {
    let mut entries = Vec::new();
    while let Some(thunk) = thunks.next::<ImageNtHeaders64>()? {
        let iat_slot_rva = u32::try_from(entries.len() * 8)
            .ok()
            .and_then(|offset| iat_rva.checked_add(offset))
            .filter(|&rva| rva.checked_add(8).is_some_and(|end| end <= size_of_image))
            .ok_or_else(|| {
                PeError::Malformed(format!("IAT at {iat_rva:#x} runs outside the image"))
            })?;
        entries.push(ImportEntry {
            symbol: convert_import(import(thunk)?),
            iat_slot_rva,
        });
    }
    Ok(entries)
}

fn parse_exports(file: &PeFile64<'_>) -> Result<Vec<ExportInfo>, PeError> {
    let Some(table) = file.export_table()? else {
        return Ok(Vec::new());
    };
    Ok(table
        .exports()?
        .into_iter()
        // An address of 0 marks an unused slot in the address table (a gap
        // in the ordinals), not an export at the image base.
        .filter(|e| !matches!(e.target, ExportTarget::Address(0)))
        .map(|e| {
            let (rva, forward) = match e.target {
                ExportTarget::Address(rva) => (Some(rva), None),
                ExportTarget::ForwardByName(d, n) => {
                    (None, Some(format!("{}.{}", utf8(d), utf8(n))))
                }
                ExportTarget::ForwardByOrdinal(d, o) => {
                    (None, Some(format!("{}.#{}", utf8(d), o.0)))
                }
            };
            ExportInfo {
                name: e.name.map(utf8),
                ordinal: e.ordinal.0,
                rva,
                forward,
            }
        })
        .collect())
}

fn parse_tls(
    file: &PeFile64<'_>,
    data: &[u8],
    image_base: u64,
    size_of_image: u32,
) -> Result<Option<TlsInfo>, PeError> {
    let Some(dd) = file.data_directory(pe::IMAGE_DIRECTORY_ENTRY_TLS) else {
        return Ok(None);
    };
    let directory_rva = dd.virtual_address.get(LE);
    if directory_rva == 0 {
        return Ok(None);
    }
    let sections = file.section_table();
    let tls = sections
        .pe_data_at(data, directory_rva)
        .ok_or_else(|| PeError::Malformed("TLS directory outside of sections".into()))?;
    let callbacks_va = layout::read_u64(tls, layout::TLS64_ADDRESS_OF_CALLBACKS)
        .ok_or_else(|| PeError::Malformed("truncated TLS directory".into()))?;

    let mut callback_rvas = Vec::new();
    if callbacks_va != 0 {
        let array_rva = va_to_rva(callbacks_va, image_base, size_of_image)?;
        let array = sections
            .pe_data_at(data, array_rva)
            .ok_or_else(|| PeError::Malformed("TLS callback array outside of sections".into()))?;
        for slot in array.as_chunks::<8>().0.iter().take(MAX_TLS_CALLBACKS) {
            let va = u64::from_le_bytes(*slot);
            if va == 0 {
                break;
            }
            callback_rvas.push(va_to_rva(va, image_base, size_of_image)?);
        }
    }
    Ok(Some(TlsInfo {
        directory_rva,
        callbacks_va,
        callback_rvas,
    }))
}

/// The RVA of `va`, which must lie inside the image: the loader calls the
/// TLS callbacks at these addresses.
fn va_to_rva(va: u64, image_base: u64, size_of_image: u32) -> Result<u32, PeError> {
    va.checked_sub(image_base)
        .and_then(|rva| u32::try_from(rva).ok())
        .filter(|&rva| rva < size_of_image)
        .ok_or_else(|| PeError::Malformed(format!("VA 0x{va:x} is outside the image")))
}

#[cfg(test)]
mod tests {
    use super::{ImageInfo, ImportSymbol};
    use crate::PeError;
    use crate::layout::dir;

    const BASE: u64 = 0x1_4000_0000;
    /// RVA and file offset of the test image's only section.
    const RVA: u32 = 0x1000;
    const FILE: u32 = 0x200;
    const SIZE_OF_IMAGE: u32 = 0x2000;
    const DIR_EXPORT: usize = 0;
    const DIR_TLS: usize = 9;

    /// A PE32+ image with one section, written field by field.
    struct Image {
        machine: u16,
        magic: u16,
        characteristics: u16,
        dirs: [(u32, u32); 16],
        section: Vec<u8>,
        virtual_size: u32,
    }

    impl Image {
        fn new() -> Self {
            Image {
                machine: 0x8664,
                magic: 0x20B,
                characteristics: 0x0022,
                dirs: [(0, 0); 16],
                section: vec![0; 0x400],
                virtual_size: 0x400,
            }
        }

        /// Writes `bytes` at `offset` in the section and returns their RVA.
        fn put(&mut self, offset: usize, bytes: &[u8]) -> u32 {
            self.section[offset..offset + bytes.len()].copy_from_slice(bytes);
            RVA + offset as u32
        }

        fn put_u32s(&mut self, offset: usize, values: &[u32]) -> u32 {
            let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
            self.put(offset, &bytes)
        }

        fn put_u64s(&mut self, offset: usize, values: &[u64]) -> u32 {
            let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
            self.put(offset, &bytes)
        }

        fn build(&self) -> Vec<u8> {
            let mut out = vec![0u8; FILE as usize];
            out[..2].copy_from_slice(b"MZ");
            out[0x3C..0x40].copy_from_slice(&0x40u32.to_le_bytes());
            let mut h = Vec::new();
            h.extend_from_slice(b"PE\0\0");
            // IMAGE_FILE_HEADER
            h.extend_from_slice(&self.machine.to_le_bytes());
            h.extend_from_slice(&1u16.to_le_bytes()); // NumberOfSections
            h.extend_from_slice(&0x6000_0000u32.to_le_bytes()); // TimeDateStamp
            h.extend_from_slice(&[0; 8]); // symbol table
            h.extend_from_slice(&240u16.to_le_bytes()); // SizeOfOptionalHeader
            h.extend_from_slice(&self.characteristics.to_le_bytes());
            // IMAGE_OPTIONAL_HEADER64
            let mut opt = vec![0u8; 112];
            opt[..2].copy_from_slice(&self.magic.to_le_bytes());
            opt[16..20].copy_from_slice(&0x1800u32.to_le_bytes()); // AddressOfEntryPoint
            opt[24..32].copy_from_slice(&BASE.to_le_bytes());
            opt[32..36].copy_from_slice(&0x1000u32.to_le_bytes()); // SectionAlignment
            opt[36..40].copy_from_slice(&0x200u32.to_le_bytes()); // FileAlignment
            opt[56..60].copy_from_slice(&SIZE_OF_IMAGE.to_le_bytes());
            opt[60..64].copy_from_slice(&FILE.to_le_bytes()); // SizeOfHeaders
            opt[68..70].copy_from_slice(&3u16.to_le_bytes()); // Subsystem
            opt[70..72].copy_from_slice(&0x0160u16.to_le_bytes()); // DllCharacteristics
            opt[72..80].copy_from_slice(&0x10_0000u64.to_le_bytes()); // stack reserve
            opt[80..88].copy_from_slice(&0x1000u64.to_le_bytes()); // stack commit
            opt[108..112].copy_from_slice(&16u32.to_le_bytes());
            h.extend_from_slice(&opt);
            for (rva, size) in self.dirs {
                h.extend_from_slice(&rva.to_le_bytes());
                h.extend_from_slice(&size.to_le_bytes());
            }
            // IMAGE_SECTION_HEADER
            h.extend_from_slice(b".rdata\0\0");
            h.extend_from_slice(&self.virtual_size.to_le_bytes());
            h.extend_from_slice(&RVA.to_le_bytes());
            h.extend_from_slice(&(self.section.len() as u32).to_le_bytes());
            h.extend_from_slice(&FILE.to_le_bytes());
            h.extend_from_slice(&[0; 12]);
            h.extend_from_slice(&0x4000_0040u32.to_le_bytes());
            out[0x40..0x40 + h.len()].copy_from_slice(&h);
            out.extend_from_slice(&self.section);
            out
        }

        fn parse(&self) -> Result<ImageInfo, PeError> {
            ImageInfo::parse(&self.build())
        }
    }

    /// Imports `kernel32.dll!CreateFileW` (hint 5) and `kernel32.dll!#7`.
    fn with_imports(original_first_thunk: bool, iat: usize) -> Image {
        let mut image = Image::new();
        let name = image.put(0x90, b"kernel32.dll\0");
        let by_name = image.put(0x80, b"\x05\0CreateFileW\0");
        let thunks = [u64::from(by_name), 0x8000_0000_0000_0007, 0];
        let int = if original_first_thunk {
            image.put_u64s(0x40, &thunks)
        } else {
            0
        };
        let iat = image.put_u64s(iat, &thunks);
        let descriptors = image.put_u32s(0, &[int, 0, 0, name, iat]);
        image.dirs[dir::IMPORT] = (descriptors, 40);
        image
    }

    /// A TLS directory whose callback array holds `callbacks` and a null.
    fn with_tls(callbacks: &[u64]) -> Image {
        let mut image = Image::new();
        let mut array = callbacks.to_vec();
        array.push(0);
        let array = image.put_u64s(0x240, &array);
        let directory = image.put_u64s(0x200, &[0, 0, 0, BASE + u64::from(array), 0]);
        image.dirs[DIR_TLS] = (directory, 40);
        image
    }

    #[test]
    fn headers_are_read() {
        let info = Image::new().parse().unwrap();
        assert_eq!(info.machine, 0x8664);
        assert_eq!(info.timestamp, 0x6000_0000);
        assert_eq!(info.image_base, BASE);
        assert_eq!(info.size_of_image, SIZE_OF_IMAGE);
        assert_eq!(info.entry_rva, 0x1800);
        assert_eq!(info.subsystem_name(), "windows-cui");
        assert_eq!(info.dll_characteristics, 0x0160);
        assert_eq!((info.stack_reserve, info.stack_commit), (0x10_0000, 0x1000));
        assert!(!info.is_dll());
        assert_eq!(info.sections.len(), 1);
        let s = &info.sections[0];
        assert_eq!(s.name, ".rdata");
        assert_eq!(
            (s.rva, s.virtual_size, s.file_offset, s.file_size),
            (RVA, 0x400, FILE, 0x400)
        );
        assert!(info.imports.is_empty() && info.delay_imports.is_empty());
        assert!(info.exports.is_empty());
        assert!(info.tls.is_none() && info.codeview.is_none());
        assert!(!info.has_relocations && !info.has_exception_table && !info.has_load_config);
    }

    #[test]
    fn the_dll_flag_and_directories_are_seen() {
        let mut image = Image::new();
        image.characteristics = 0x2022;
        image.dirs[dir::BASERELOC] = (RVA, 8);
        image.dirs[dir::EXCEPTION] = (RVA, 12);
        image.dirs[dir::LOAD_CONFIG] = (RVA, 0);
        let info = image.parse().unwrap();
        assert!(info.is_dll());
        assert!(info.has_relocations && info.has_exception_table);
        assert!(!info.has_load_config, "a directory of size 0 is absent");

        image.characteristics |= 1;
        assert!(!image.parse().unwrap().has_relocations, "RELOCS_STRIPPED");
    }

    #[test]
    fn other_kinds_of_image_are_unsupported() {
        let mut arm = Image::new();
        arm.machine = 0xAA64;
        assert!(matches!(arm.parse(), Err(PeError::Unsupported(_))));
        let mut pe32 = Image::new();
        pe32.magic = 0x10B;
        assert!(matches!(pe32.parse(), Err(PeError::Unsupported(_))));
    }

    #[test]
    fn garbage_is_malformed() {
        assert!(matches!(ImageInfo::parse(b""), Err(PeError::Malformed(_))));
        assert!(matches!(
            ImageInfo::parse(b"MZ"),
            Err(PeError::Malformed(_))
        ));
    }

    #[test]
    fn an_rva_maps_to_its_file_offset_only_inside_file_backed_data() {
        let mut image = Image::new();
        let mut info = image.parse().unwrap();
        assert_eq!(info.rva_to_file_offset(RVA), Some(FILE));
        assert_eq!(info.rva_to_file_offset(RVA + 0x3FF), Some(FILE + 0x3FF));
        assert_eq!(info.rva_to_file_offset(RVA + 0x400), None);
        assert_eq!(info.rva_to_file_offset(RVA - 1), None);
        assert_eq!(info.rva_to_file_offset(0), None);

        // Raw data padded past the virtual size is not part of the section.
        image.virtual_size = 0x123;
        info = image.parse().unwrap();
        assert_eq!(info.rva_to_file_offset(RVA + 0x122), Some(FILE + 0x122));
        assert_eq!(info.rva_to_file_offset(RVA + 0x123), None);

        // More virtual than raw: the tail is zero fill with no file bytes.
        info.sections[0].virtual_size = 0x1000;
        assert_eq!(info.rva_to_file_offset(RVA + 0x400), None);

        info.sections[0].file_offset = u32::MAX - 1;
        assert_eq!(info.rva_to_file_offset(RVA + 1), Some(u32::MAX));
        assert_eq!(info.rva_to_file_offset(RVA + 2), None);
    }

    #[test]
    fn imports_are_paired_with_their_iat_slots() {
        let info = with_imports(true, 0x60).parse().unwrap();
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.import_count(), 2);
        let module = &info.imports[0];
        assert_eq!(module.dll, "kernel32.dll");
        let name = ImportSymbol::Name {
            hint: 5,
            name: "CreateFileW".into(),
        };
        assert_eq!(module.entries[0].symbol, name);
        assert_eq!(module.entries[0].iat_slot_rva, RVA + 0x60);
        assert_eq!(module.entries[1].symbol, ImportSymbol::Ordinal(7));
        assert_eq!(module.entries[1].iat_slot_rva, RVA + 0x68);
        assert_eq!(module.entries[0].symbol.to_string(), "CreateFileW");
        assert_eq!(module.entries[1].symbol.to_string(), "#7");
    }

    #[test]
    fn imports_without_a_name_table_are_read_from_the_iat() {
        let info = with_imports(false, 0x60).parse().unwrap();
        let entries = &info.imports[0].entries;
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].symbol, ImportSymbol::Ordinal(7));
        assert_eq!(entries[1].iat_slot_rva, RVA + 0x68);
    }

    #[test]
    fn an_iat_outside_the_image_is_malformed() {
        let mut image = with_imports(true, 0x60);
        // The last slot that fits ends exactly at SizeOfImage.
        image.put_u32s(16, &[SIZE_OF_IMAGE - 16]);
        assert_eq!(
            image.parse().unwrap().imports[0].entries[1].iat_slot_rva,
            SIZE_OF_IMAGE - 8
        );
        image.put_u32s(16, &[SIZE_OF_IMAGE - 15]);
        assert!(matches!(image.parse(), Err(PeError::Malformed(_))));
        image.put_u32s(16, &[u32::MAX - 8]);
        assert!(matches!(image.parse(), Err(PeError::Malformed(_))));
    }

    #[test]
    fn exports_keep_names_ordinals_and_forwards_and_skip_unused_slots() {
        let mut image = Image::new();
        let dll = image.put(0x150, b"test.dll\0");
        let alpha = image.put(0x160, b"alpha\0");
        let fwd = image.put(0x168, b"fwd\0");
        let target = image.put(0x170, b"other.Target\0");
        let by_ordinal = image.put(0x180, b"other.#12\0");
        let addresses = image.put_u32s(0x130, &[0x1800, 0, target, by_ordinal, 0x1900]);
        let names = image.put_u32s(0x144, &[alpha, fwd]);
        let ordinals = image.put(0x14C, &[0, 0, 2, 0]);
        let directory =
            image.put_u32s(0x100, &[0, 0, 0, dll, 10, 5, 2, addresses, names, ordinals]);
        image.dirs[DIR_EXPORT] = (directory, 0x90);

        let exports = image.parse().unwrap().exports;
        let seen: Vec<_> = exports
            .iter()
            .map(|e| (e.ordinal, e.name.as_deref(), e.rva, e.forward.as_deref()))
            .collect();
        assert_eq!(
            seen,
            [
                (10, Some("alpha"), Some(0x1800), None),
                (12, Some("fwd"), None, Some("other.Target")),
                (13, None, None, Some("other.#12")),
                (14, None, Some(0x1900), None),
            ]
        );
    }

    #[test]
    fn tls_callbacks_are_listed_in_order() {
        let info = with_tls(&[BASE + 0x1800, BASE + 0x1010]).parse().unwrap();
        let tls = info.tls.unwrap();
        assert_eq!(tls.directory_rva, RVA + 0x200);
        assert_eq!(tls.callbacks_va, BASE + u64::from(RVA) + 0x240);
        assert_eq!(tls.callback_rvas, [0x1800, 0x1010]);
    }

    #[test]
    fn a_tls_directory_without_callbacks_has_none() {
        let mut image = with_tls(&[]);
        assert!(image.parse().unwrap().tls.unwrap().callback_rvas.is_empty());
        image.put_u64s(0x200 + 24, &[0]);
        let tls = image.parse().unwrap().tls.unwrap();
        assert_eq!(tls.callbacks_va, 0);
        assert!(tls.callback_rvas.is_empty());
    }

    #[test]
    fn a_tls_directory_or_callback_array_outside_the_sections_is_malformed() {
        let mut image = with_tls(&[]);
        image.put_u64s(0x200 + 24, &[BASE + 0x800]);
        assert!(matches!(image.parse(), Err(PeError::Malformed(_))));
        image.put_u64s(0x200 + 24, &[BASE - 8]);
        assert!(matches!(image.parse(), Err(PeError::Malformed(_))));
        // The last 8 bytes of the section cannot hold the callbacks field.
        image.dirs[DIR_TLS] = (RVA + 0x3F8, 40);
        assert!(matches!(image.parse(), Err(PeError::Malformed(_))));
        image.dirs[DIR_TLS] = (0x800, 40);
        assert!(matches!(image.parse(), Err(PeError::Malformed(_))));
    }

    #[test]
    fn a_tls_callback_outside_the_image_is_malformed() {
        let last = BASE + u64::from(SIZE_OF_IMAGE) - 1;
        assert_eq!(
            with_tls(&[last])
                .parse()
                .unwrap()
                .tls
                .unwrap()
                .callback_rvas,
            [SIZE_OF_IMAGE - 1]
        );
        for outside in [last + 1, BASE + 0x8000_0000, BASE - 1] {
            assert!(
                matches!(with_tls(&[outside]).parse(), Err(PeError::Malformed(_))),
                "{outside:#x}"
            );
        }
    }

    #[test]
    fn the_symbol_key_is_the_guid_in_windows_order_then_the_age() {
        let cv = super::CodeViewInfo {
            pdb_path: "a.pdb".into(),
            guid: [
                0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E,
                0x0F, 0x10,
            ],
            age: 0x1A,
        };
        assert_eq!(cv.symbol_key(), "0403020106050807090A0B0C0D0E0F101A");
    }

    /// No header or table value may make the parser panic.
    #[test]
    fn damaged_images_do_not_panic() {
        let mut full = with_imports(true, 0x60);
        let array = full.put_u64s(0x240, &[BASE + 0x1800, 0]);
        let directory = full.put_u64s(0x200, &[0, 0, 0, BASE + u64::from(array), 0]);
        full.dirs[DIR_TLS] = (directory, 40);
        full.dirs[dir::BASERELOC] = (RVA + 0x300, 8);
        let good = full.build();
        assert!(ImageInfo::parse(&good).is_ok());

        for len in 0..good.len() {
            let _ = ImageInfo::parse(&good[..len]);
        }
        for at in 0..good.len() {
            for value in [0x00, 0x01, 0x7F, 0x80, 0xFF] {
                let mut bad = good.clone();
                bad[at] = value;
                let _ = ImageInfo::parse(&bad).map(|info| {
                    for rva in [0, RVA, RVA + 0x3FF, u32::MAX] {
                        let _ = info.rva_to_file_offset(rva);
                    }
                });
            }
            if at + 4 <= good.len() {
                let mut bad = good.clone();
                bad[at..at + 4].copy_from_slice(&[0xFF; 4]);
                let _ = ImageInfo::parse(&bad);
            }
        }
    }
}
