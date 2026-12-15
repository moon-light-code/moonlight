//! Everything specific to the title: its container formats, build
//! identities, and the hooks we place in its code (located by per-build
//! offsets or byte-pattern signatures).

pub mod hooks;
pub mod mips;
pub mod prompts;
pub mod settings;
pub mod sgd5;
pub mod subrender;

/// A single machine-code patch within a known build image.
#[derive(Debug, Clone, Copy)]
pub struct CodePatch {
    pub name: &'static str,
    pub rva: usize,
    pub expect: &'static [u8],
    pub write: &'static [u8],
}

/// A specific build of the title executable we know how to run.
#[derive(Debug, Clone, Copy)]
pub struct KnownBuild {
    /// Our own label, e.g. "1.0.0 retail".
    pub label: &'static str,
    /// BLAKE3 of the original executable, hex.
    pub blake3: &'static str,
    /// Checked offsets for the button prompt hook.
    pub key_prompts: prompts::HookOffsets,
    /// Spatial reflection and shadow denoisers replaced by DLSS Ray Reconstruction.
    pub denoiser_filters: &'static [CodePatch],
    /// Temporal reflection and GI history, disabled only by LARP_TITLE_DENOISERS=0.
    pub denoiser_histories: &'static [CodePatch],
}

/// Builds for which we have checked denoiser offsets.
pub const KNOWN_BUILDS: &[KnownBuild] = &[KnownBuild {
    label: "Series X 1.0.2.1",
    blake3: "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93",
    key_prompts: prompts::HookOffsets {
        movie_address_builder: prompts::PointerOffset(0x62f_3388),
        string_assign: prompts::CodeOffset(0xeb_ba60),
        class_lookup: prompts::CodeOffset(0x58f_2b90),
        // push rsi; push rdi; push rbx; sub rsp, 0x60
        class_lookup_entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x60],
    },
    denoiser_filters: &[
        CodePatch {
            name: "reflections: spatial filter off",
            rva: 0x15e_b674,
            expect: &[0x0f, 0x97, 0x05, 0xdd, 0x28, 0x56, 0x05],
            write: &[0xc6, 0x05, 0xdd, 0x28, 0x56, 0x05, 0x00],
        },
        CodePatch {
            name: "reflections: blur count 0",
            rva: 0x1ee_d726,
            expect: &[0x8b, 0x8d, 0x38, 0x01, 0x00, 0x00],
            write: &[0x31, 0xc9, 0x0f, 0x1f, 0x40, 0x00],
        },
    ],
    denoiser_histories: &[
        CodePatch {
            name: "reflections: history length 1",
            rva: 0x358_e470,
            expect: &[0x8b, 0x0d, 0xd6, 0xfa, 0x5b, 0x03],
            write: &[0xb9, 0x01, 0x00, 0x00, 0x00, 0x90],
        },
        CodePatch {
            name: "reflections: history length 1 (second)",
            rva: 0x358_e486,
            expect: &[0x8b, 0x35, 0xc4, 0xfa, 0x5b, 0x03],
            write: &[0xbe, 0x01, 0x00, 0x00, 0x00, 0x90],
        },
        CodePatch {
            name: "reflections: camera cut each frame",
            rva: 0x22_af09,
            expect: &[0x0f, 0x84, 0x03, 0x01, 0x00, 0x00],
            write: &[0x66, 0x0f, 0x1f, 0x44, 0x00, 0x00],
        },
        CodePatch {
            name: "GI: camera cut each frame",
            rva: 0x22_a3e9,
            expect: &[0x0f, 0x44, 0xd1],
            write: &[0x0f, 0x1f, 0x00],
        },
    ],
}];

/// Looks up a build by the BLAKE3 hash of its executable.
pub fn identify(blake3_hex: &str) -> Option<&'static KnownBuild> {
    KNOWN_BUILDS
        .iter()
        .find(|b| b.blake3.eq_ignore_ascii_case(blake3_hex))
}

/// The name of the build declaration for an executable called `exe_name`:
/// a text file beside it.
pub fn declaration_name(exe_name: &str) -> String {
    format!("{exe_name}.larp-build")
}

/// Why a build declaration was not used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeclarationError {
    /// A `base=` or `file=` line is missing.
    Missing(&'static str),
    /// `file=` names another executable than the one being run.
    OtherFile { declared: String },
    /// `base=` is not a build this program knows.
    UnknownBase { declared: String },
}

impl std::fmt::Display for DeclarationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing(key) => write!(f, "no `{key}=` line"),
            Self::OtherFile { declared } => {
                write!(f, "it was written for another executable (file={declared})")
            }
            Self::UnknownBase { declared } => {
                write!(f, "its base build is not a known build (base={declared})")
            }
        }
    }
}

/// The known build a modified executable declares itself to be.
///
/// A mod that edits the title's executable on disk changes its BLAKE3, so
/// [`identify`] no longer knows it and every per-build hook stays off. Such
/// a mod can put a declaration beside the executable (see
/// [`declaration_name`]) with two lines:
///
/// ```text
/// base=<BLAKE3 of the known build the file was made from>
/// file=<BLAKE3 of the modified file itself>
/// ```
///
/// `text` is that file's content and `file_blake3_hex` the hash of the
/// executable being run. The declaration counts only when `file=` is that
/// very hash, so it never carries over to another executable, and only when
/// `base=` is a known build. Blank lines and lines starting with `#` are
/// skipped; the last line of a key wins.
pub fn declared_build(
    file_blake3_hex: &str,
    text: &str,
) -> Result<&'static KnownBuild, DeclarationError> {
    let mut base = None;
    let mut file = None;
    for line in text.lines() {
        let line = line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim().to_ascii_lowercase().as_str() {
            "base" => base = Some(value.trim()),
            "file" => file = Some(value.trim()),
            _ => {}
        }
    }
    let base = base.ok_or(DeclarationError::Missing("base"))?;
    let file = file.ok_or(DeclarationError::Missing("file"))?;
    if !file.eq_ignore_ascii_case(file_blake3_hex) {
        return Err(DeclarationError::OtherFile {
            declared: file.to_owned(),
        });
    }
    identify(base).ok_or_else(|| DeclarationError::UnknownBase {
        declared: base.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hash of some modified executable: no real file.
    const MODIFIED: &str = "5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a";

    #[test]
    fn a_declaration_for_this_file_names_its_base_build() {
        let base = KNOWN_BUILDS[0].blake3;
        let text = format!(
            "# made by a mod\r\nbase={base}\r\nfile = {}\r\n",
            MODIFIED.to_uppercase()
        );
        let build = declared_build(MODIFIED, &text).expect("declaration accepted");
        assert_eq!(build.blake3, base);
    }

    #[test]
    fn a_declaration_for_another_file_is_refused() {
        let base = KNOWN_BUILDS[0].blake3;
        let other = "0".repeat(64);
        let text = format!("base={base}\nfile={other}\n");
        assert_eq!(
            declared_build(MODIFIED, &text).unwrap_err(),
            DeclarationError::OtherFile { declared: other }
        );
    }

    #[test]
    fn a_declaration_of_an_unknown_base_is_refused() {
        let text = format!("base={MODIFIED}\nfile={MODIFIED}\n");
        assert_eq!(
            declared_build(MODIFIED, &text).unwrap_err(),
            DeclarationError::UnknownBase {
                declared: MODIFIED.to_owned()
            }
        );
    }

    #[test]
    fn a_declaration_needs_both_lines() {
        let base = KNOWN_BUILDS[0].blake3;
        assert_eq!(
            declared_build(MODIFIED, &format!("base={base}\n")).unwrap_err(),
            DeclarationError::Missing("file")
        );
        assert_eq!(
            declared_build(MODIFIED, &format!("file={MODIFIED}\n")).unwrap_err(),
            DeclarationError::Missing("base")
        );
        assert_eq!(
            declared_build(MODIFIED, "").unwrap_err(),
            DeclarationError::Missing("base")
        );
    }

    #[test]
    fn the_declaration_sits_beside_the_executable() {
        assert_eq!(
            declaration_name("game_scarlett_master.exe"),
            "game_scarlett_master.exe.larp-build"
        );
    }

    #[test]
    fn denoiser_patches_match_lengths() {
        for build in KNOWN_BUILDS {
            for patch in build.denoiser_filters.iter().chain(build.denoiser_histories) {
                assert!(!patch.write.is_empty(), "{}", patch.name);
                assert_eq!(patch.expect.len(), patch.write.len(), "{}", patch.name);
            }
        }
    }
}
