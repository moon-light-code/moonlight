//! Save profile rules shared by the runtime (`larp-hle`) and the launcher, so
//! the two always agree on which names are allowed and where a profile's
//! files live.
//!
//! Inside the title's data folder (`<data>\7952987A`), the default profile
//! (empty name) uses the folders VODKA always used: `saves`, `settings.ini`
//! and `storage`. A named profile keeps its own under `profiles\<name>`.

use std::path::{Path, PathBuf};

/// Longest profile name, in characters.
pub const MAX_NAME: usize = 40;

/// The folder that holds the named profiles.
pub const PROFILES: &str = "profiles";
/// Story saves.
pub const SAVES: &str = "saves";
/// VODKA's graphics settings.
pub const SETTINGS: &str = "settings.ini";
/// The game's persistent local storage (its own options menu).
pub const STORAGE: &str = "storage";

/// `file` of save profile `name`, inside the title's data folder `title`:
/// `title\file` for the default profile, `title\profiles\<name>\file` for a
/// named one.
pub fn path(title: &Path, name: &str, file: &str) -> PathBuf {
    if name.is_empty() {
        title.join(file)
    } else {
        title.join(PROFILES).join(name).join(file)
    }
}

/// [`path`] relative to the title's data folder, with `/` between parts.
pub fn relative(name: &str, file: &str) -> String {
    if name.is_empty() {
        file.to_owned()
    } else {
        format!("{PROFILES}/{name}/{file}")
    }
}

/// Why `name` cannot name a save profile's folder, if it cannot. A name is 1
/// to [`MAX_NAME`] letters, digits, spaces, `-`, `_` or `.`, does not start or
/// end with a space or `.`, and is not a name Windows reserves (`CON`,
/// `COM1`, ...) or `default` (the folder-less default profile).
pub fn name_problem(name: &str) -> Option<String> {
    let chars = name.chars().count();
    if chars == 0 {
        return Some("Give the profile a name".into());
    }
    if chars > MAX_NAME {
        return Some(format!(
            "Profile names can be at most {MAX_NAME} characters"
        ));
    }
    if !name
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
    {
        return Some("Use letters, digits, spaces, - _ and . in profile names".into());
    }
    if name.starts_with([' ', '.']) || name.ends_with([' ', '.']) {
        return Some("Profile names cannot start or end with a space or a dot".into());
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        return Some(format!("Windows reserves the name {name}; pick another"));
    }
    if name.eq_ignore_ascii_case("default") {
        return Some("\"Default\" is the built-in profile; pick another name".into());
    }
    None
}

/// Whether `name` can name a save profile's folder (see [`name_problem`]).
pub fn valid_name(name: &str) -> bool {
    name_problem(name).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_rules() {
        for good in [
            "Modded",
            "100 run",
            "Run 2",
            "a.b",
            "é",
            "COM10",
            "Console",
            &"x".repeat(40),
        ] {
            assert!(valid_name(good), "{good}");
        }
        for bad in [
            "",
            " lead",
            "trail ",
            ".dot",
            "dot.",
            "a/b",
            "a\\b",
            "a:b",
            "CON",
            "con.txt",
            "COM1",
            "lpt9",
            "Default",
            "DEFAULT",
            &"x".repeat(41),
        ] {
            assert!(!valid_name(bad), "{bad}");
        }
    }

    #[test]
    fn default_keeps_the_old_folders() {
        let title = Path::new("data").join("7952987A");
        assert_eq!(path(&title, "", SAVES), title.join("saves"));
        assert_eq!(
            path(&title, "Modded", SAVES),
            title.join("profiles").join("Modded").join("saves")
        );
        assert_eq!(relative("", STORAGE), "storage");
        assert_eq!(relative("Modded", SETTINGS), "profiles/Modded/settings.ini");
    }
}
