//! VODKA (a larp-based host) has a keyboard and mouse mode of its own: a pretend controller from the
//! keys, mouse look, its own game-action bindings and key prompts. They change the same places in
//! the game as truekeys, so with truekeys they have to be off. One line of VODKA's bindings file
//! does that: `Enabled = 0`.
//!
//! The installer's VODKA option writes that line into the game folder's `bindings.ini` (where VODKA
//! keeps it unless told otherwise) and puts `vodka = on` in truekeys.ini. VODKA's launcher can use
//! another file (a path picked in its settings, or its data folder's when the game folder isn't
//! writable); it always hands the game the file it uses in `LARP_MNK_BINDINGS`. So at start the
//! plug-in reads that file: with `vodka = on` and the mode still on there, it writes the line and
//! asks for one restart (VODKA reads the file before any game DLL runs). Without `vodka = on` it only
//! says in the log that the two fight.
//!
//! The edit: the last `Enabled` line (VODKA takes the last) becomes `Enabled = 0`, with a comment
//! holding the line that was there (`# truekeys; before: Enabled = 1`), or a new first line when
//! there was none (`before: not set`). VODKA drops everything after a `#`. Putting back restores
//! the old line exactly; with `vodka = off` again the plug-in does that itself. The installer
//! (installer/src/vodka.rs) writes and undoes the same lines.

use alloc::string::String;
use alloc::vec::Vec;

pub const NOTE: &str = "# truekeys; before: ";
pub const UNSET: &str = "not set";

/// VODKA's on / off words (its `parse_flag`); `None`: neither.
pub fn flag(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "on" | "true" | "yes" => Some(true),
        "0" | "off" | "false" | "no" => Some(false),
        _ => None,
    }
}

/// The last `Enabled` line: its index and value (without a comment), if any.
fn enabled_line(lines: &[&str]) -> Option<(usize, String)> {
    lines.iter().enumerate().rev().find_map(|(i, l)| {
        let code = l.split('#').next().unwrap_or("").trim();
        let (k, v) = code.split_once('=')?;
        k.trim().eq_ignore_ascii_case("Enabled").then(|| (i, String::from(v.trim())))
    })
}

/// Whether VODKA's own keyboard mode is on in this file (it is unless a line says otherwise).
pub fn mode_on(text: &str) -> bool {
    let lines: Vec<&str> = text.trim_start_matches('\u{FEFF}').lines().collect();
    enabled_line(&lines).is_none_or(|(_, v)| flag(&v) != Some(false))
}

/// The file with VODKA's own keyboard mode off; `None` when it is off already.
pub fn switch_off(text: &str) -> Option<String> {
    if !mode_on(text) {
        return None;
    }
    let bom = if text.starts_with('\u{FEFF}') { "\u{FEFF}" } else { "" };
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text[bom.len()..].lines().map(String::from).collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    match enabled_line(&refs) {
        Some((i, _)) => lines[i] = alloc::format!("Enabled = 0  {NOTE}{}", lines[i].trim_end()),
        None => lines.insert(0, alloc::format!("Enabled = 0  {NOTE}{UNSET}")),
    }
    let mut out = String::from(bom);
    for l in lines {
        out.push_str(&l);
        out.push_str(eol);
    }
    Some(out)
}

/// The file with truekeys' lines put back as they were (`None`: none of ours in it).
pub fn switch_back(text: &str) -> Option<String> {
    if !text.contains(NOTE) {
        return None;
    }
    let bom = if text.starts_with('\u{FEFF}') { "\u{FEFF}" } else { "" };
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = String::from(bom);
    for l in text[bom.len()..].lines() {
        match l.split_once(NOTE) {
            Some((_, before)) if before.trim() == UNSET => {}
            Some((_, before)) => {
                out.push_str(before);
                out.push_str(eol);
            }
            None => {
                out.push_str(l);
                out.push_str(eol);
            }
        }
    }
    Some(out)
}

/// The in-game note after switching VODKA's mode off.
pub const RESTART_NOTE: &str = "VODKA's own keyboard mode was on: truekeys switched it off. Restart the game once.";

/// What the start-up check found (for the log and the in-game note).
#[derive(Debug, PartialEq)]
pub enum Found {
    /// Not started by VODKA's launcher (no `LARP_MNK_BINDINGS`), or `LARP_MNK=0` has the mode off.
    NoFile,
    /// The mode is off in the file.
    Off,
    /// The mode was on; switched off in the file: it takes effect from the next start.
    SwitchedOff,
    /// The mode is on, and truekeys isn't set up for VODKA (or couldn't write the file).
    On,
}

/// The start-up check: `vodka`: the `vodka = on` option. Returns what it found and a log line.
#[cfg(not(test))]
pub fn check(vodka: bool) -> (Found, String) {
    if host::sys::env_var("LARP_MNK").is_some_and(|v| flag(&String::from_utf16_lossy(&v)) == Some(false)) {
        return (Found::NoFile, String::from("VODKA: its own keyboard mode is off (LARP_MNK=0)"));
    }
    let Some(units) = host::sys::env_var("LARP_MNK_BINDINGS") else {
        let l = if vodka { "VODKA: vodka = on, but the game wasn't started by VODKA's launcher (no LARP_MNK_BINDINGS): nothing to check" } else { "" };
        return (Found::NoFile, String::from(l));
    };
    let shown = String::from_utf16_lossy(&units);
    let path = host::sys::WidePath::from_units(&units);
    // VODKA's launcher writes the file before the start; a missing file is VODKA's default (on).
    let text = host::sys::read_file(&path, 1 << 20).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    if !vodka {
        // Set up for VODKA before and not now: its file as it was.
        if let Some(old) = switch_back(&text) {
            let l = if host::sys::write_file_atomic(&path, old.as_bytes()) {
                alloc::format!("VODKA: vodka = off, so its own keyboard mode setting is back as it was ({shown}); restart the game for it to apply")
            } else {
                alloc::format!("VODKA WARNING: vodka = off, but {shown} couldn't be written to put its Enabled line back")
            };
            return (Found::NoFile, l);
        }
    }
    if !mode_on(&text) {
        return (Found::Off, alloc::format!("VODKA: its own keyboard mode is off ({shown})"));
    }
    if !vodka {
        return (
            Found::On,
            alloc::format!(
                "VODKA WARNING: its own keyboard and mouse mode is on ({shown}) and fights truekeys' keys and mouse: run the truekeys installer with the VODKA option, or put Enabled = 0 in that file"
            ),
        );
    }
    let new = switch_off(&text).unwrap_or_default();
    if host::sys::write_file_atomic(&path, new.as_bytes()) {
        (Found::SwitchedOff, alloc::format!("VODKA: its own keyboard mode was on; switched off in {shown} (Enabled = 0): restart the game once for it to apply"))
    } else {
        (Found::On, alloc::format!("VODKA WARNING: its own keyboard mode is on and {shown} couldn't be written: put Enabled = 0 in it by hand"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round(text: &str) -> String {
        let off = switch_off(text).expect("was on");
        assert!(!mode_on(&off), "{off}");
        assert_eq!(switch_off(&off), None, "a second time changes nothing");
        assert_eq!(switch_back(&off).as_deref(), Some(text), "{off}");
        off
    }

    #[test]
    fn the_mode_goes_off_and_back() {
        let off = round("Sensitivity = 0.135\nEnabled = 1\nMoveUp = W\n");
        assert_eq!(off, "Sensitivity = 0.135\nEnabled = 0  # truekeys; before: Enabled = 1\nMoveUp = W\n");
        // No Enabled line: VODKA's default is on.
        let off = round("MoveUp = W\n");
        assert!(off.starts_with("Enabled = 0  # truekeys; before: not set\n"));
        round("");
        // Windows line ends and a byte order mark stay.
        let off = round("\u{FEFF}Enabled = on # mine\r\nA = Space\r\n");
        assert!(off.starts_with("\u{FEFF}Enabled = 0") && off.contains("\r\nA = Space\r\n"));
    }

    #[test]
    fn the_last_enabled_counts() {
        assert!(!mode_on("Enabled = 1\nenabled = OFF\n"));
        assert!(mode_on("Enabled = 0\nENABLED = yes\n"));
        let off = round("Enabled = 0\nEnabled = 1\n");
        assert!(off.starts_with("Enabled = 0\nEnabled = 0  # truekeys"));
    }

    #[test]
    fn the_users_own_off_stays() {
        let mine = "Enabled = 0 # I use truekeys\n";
        assert_eq!(switch_off(mine), None);
        assert_eq!(switch_back(mine), None);
        // A comment mentioning Enabled is not a line of it.
        assert!(mode_on("# Enabled = 0\nMoveUp = W\n"));
    }
}
