//! COFF import libraries (`.lib`).
//!
//! An umbrella import library tells us which DLL provides each API that a
//! console title may link against. That is the map the runtime needs to
//! decide which of our implementations answers which import.

use object::read::archive::ArchiveFile;
use object::read::coff::{ImportFile, ImportName, ImportType};

use crate::{ImportSymbol, PeError};

/// One `dll!export` pair described by an import library.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct LibImport {
    pub dll: String,
    pub export: ImportSymbol,
    pub kind: LibImportKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LibImportKind {
    Code,
    Data,
    Const,
}

/// Result of reading an import library.
#[derive(Debug, Default)]
pub struct ImportLibrary {
    pub imports: Vec<LibImport>,
    /// Members that are not short-format import objects (regular objects,
    /// long-format import descriptors). Reported so nothing is silently lost.
    pub other_members: usize,
}

impl ImportLibrary {
    pub fn parse(data: &[u8]) -> Result<Self, PeError> {
        let archive = ArchiveFile::parse(data)?;
        let mut lib = ImportLibrary::default();
        for member in archive.members() {
            let member = member?;
            let bytes = member.data(data)?;
            match ImportFile::parse(bytes) {
                Ok(import) => lib.imports.push(LibImport {
                    dll: String::from_utf8_lossy(import.dll()).into_owned(),
                    export: match import.import() {
                        ImportName::Name(name) => ImportSymbol::Name {
                            hint: 0,
                            name: String::from_utf8_lossy(name).into_owned(),
                        },
                        ImportName::Ordinal(o) => ImportSymbol::Ordinal(o),
                    },
                    kind: match import.import_type() {
                        ImportType::Code => LibImportKind::Code,
                        ImportType::Data => LibImportKind::Data,
                        ImportType::Const => LibImportKind::Const,
                    },
                }),
                Err(_) => lib.other_members += 1,
            }
        }
        lib.imports.sort();
        lib.imports.dedup();
        Ok(lib)
    }
}

#[cfg(test)]
mod tests {
    use super::{ImportLibrary, LibImportKind};
    use crate::{ImportSymbol, PeError};

    const CODE: u16 = 0;
    const DATA: u16 = 1;
    const BY_ORDINAL: u16 = 0;
    const BY_NAME: u16 = 1 << 2;
    const NO_PREFIX: u16 = 2 << 2;
    const UNDECORATE: u16 = 3 << 2;

    /// A short-format import object.
    fn import(symbol: &str, dll: &str, ordinal: u16, flags: u16) -> Vec<u8> {
        let size = (symbol.len() + dll.len() + 2) as u32;
        let mut out = vec![0, 0, 0xFF, 0xFF, 0, 0, 0x64, 0x86, 0, 0, 0, 0];
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&ordinal.to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        for text in [symbol, dll] {
            out.extend_from_slice(text.as_bytes());
            out.push(0);
        }
        out
    }

    fn archive(members: &[Vec<u8>]) -> Vec<u8> {
        let mut out = b"!<arch>\n".to_vec();
        for member in members {
            out.extend_from_slice(format!("{:<16}", "member.dll/").as_bytes());
            out.extend_from_slice(format!("{:<12}{:<6}{:<6}{:<8}", 0, 0, 0, 644).as_bytes());
            out.extend_from_slice(format!("{:<10}`\n", member.len()).as_bytes());
            out.extend_from_slice(member);
            if member.len() % 2 == 1 {
                out.push(b'\n');
            }
        }
        out
    }

    fn name(name: &str) -> ImportSymbol {
        ImportSymbol::Name {
            hint: 0,
            name: name.into(),
        }
    }

    #[test]
    fn imports_are_read_sorted_and_without_duplicates() {
        let lib = ImportLibrary::parse(&archive(&[
            import("Zeta", "b.dll", 0, CODE | BY_NAME),
            import("_alpha", "b.dll", 0, CODE | NO_PREFIX),
            import("_beta@8", "b.dll", 0, CODE | UNDECORATE),
            import("g_table", "a.dll", 0, DATA | BY_NAME),
            import("ignored", "a.dll", 42, CODE | BY_ORDINAL),
            import("Zeta", "b.dll", 0, CODE | BY_NAME),
            b"not an import object".to_vec(),
        ]))
        .unwrap();

        assert_eq!(lib.other_members, 1);
        let seen: Vec<_> = lib
            .imports
            .iter()
            .map(|i| (i.dll.as_str(), &i.export, i.kind))
            .collect();
        assert_eq!(
            seen,
            [
                ("a.dll", &name("g_table"), LibImportKind::Data),
                ("a.dll", &ImportSymbol::Ordinal(42), LibImportKind::Code),
                ("b.dll", &name("Zeta"), LibImportKind::Code),
                ("b.dll", &name("alpha"), LibImportKind::Code),
                ("b.dll", &name("beta"), LibImportKind::Code),
            ]
        );
    }

    #[test]
    fn an_empty_archive_has_no_imports() {
        let lib = ImportLibrary::parse(&archive(&[])).unwrap();
        assert!(lib.imports.is_empty());
        assert_eq!(lib.other_members, 0);
    }

    #[test]
    fn what_is_not_an_archive_is_malformed() {
        assert!(matches!(
            ImportLibrary::parse(b""),
            Err(PeError::Malformed(_))
        ));
        assert!(matches!(
            ImportLibrary::parse(b"MZ\x90\0"),
            Err(PeError::Malformed(_))
        ));
    }

    #[test]
    fn a_member_cut_short_is_malformed() {
        let mut data = archive(&[import("Zeta", "b.dll", 0, CODE | BY_NAME)]);
        data.truncate(data.len() - 4);
        assert!(matches!(
            ImportLibrary::parse(&data),
            Err(PeError::Malformed(_))
        ));
    }
}
