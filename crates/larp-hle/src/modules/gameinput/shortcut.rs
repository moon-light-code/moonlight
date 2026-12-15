//! The launcher and the game accept the same function-key chords.
//! F7 through F10 have dedicated handlers that also see modified keys.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Shortcut {
    pub vk: u8,
    pub ctrl: bool,
    pub shift: bool,
}

impl Shortcut {
    pub const OFF: Self = Self { vk: 0, ctrl: false, shift: false };

    pub fn parse(text: &str) -> Option<Self> {
        if text.trim().eq_ignore_ascii_case("off") {
            return Some(Self::OFF);
        }
        let mut chord = Self::OFF;
        for part in text.split('+').map(str::trim) {
            if chord.vk != 0 {
                return None;
            }
            match part.to_ascii_uppercase().as_str() {
                "CTRL" if !chord.ctrl => chord.ctrl = true,
                "SHIFT" if !chord.shift => chord.shift = true,
                key @ ("F1" | "F2" | "F3" | "F4" | "F5" | "F6" | "F11" | "F12") => {
                    chord.vk = 0x6f + key[1..].parse::<u8>().ok()?;
                }
                _ => return None,
            }
        }
        (chord.vk != 0).then_some(chord)
    }

    pub fn token(self) -> String {
        if self == Self::OFF {
            return "Off".to_owned();
        }
        let ctrl = if self.ctrl { "Ctrl+" } else { "" };
        let shift = if self.shift { "Shift+" } else { "" };
        format!("{ctrl}{shift}F{}", self.vk - 0x6f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supported_chords_round_trip_and_reserved_keys_stay_free() {
        for prefix in ["", "Ctrl+", "Shift+", "Ctrl+Shift+"] {
            for n in 1..=12 {
                let text = format!("{prefix}F{n}");
                let chord = Shortcut::parse(&text);
                if (7..=10).contains(&n) {
                    assert!(chord.is_none());
                } else {
                    assert_eq!(chord.unwrap().token(), text);
                }
            }
        }
        assert_eq!(Shortcut::parse(" shift + CTRL + f6 ").unwrap().token(), "Ctrl+Shift+F6");
        assert_eq!(Shortcut::parse("off"), Some(Shortcut::OFF));
        for text in ["", "W", "Shift", "Ctrl+Off", "F1+F5", "Ctrl+Ctrl+F6", "Alt+F4", "F0", "F13"] {
            assert_eq!(Shortcut::parse(text), None, "{text}");
        }
    }
}
