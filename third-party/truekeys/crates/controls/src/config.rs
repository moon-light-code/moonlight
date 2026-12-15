//! `truekeys.ini`: which keys drive which game actions, per player state.
//!
//! ```text
//! [options]
//! aim_key = Mouse2          # while held, the [aim] section is looked at first
//! tap_ms = 120              # how long a `tap:` target stays on
//! wheel_ms = 120            # how long one mouse-wheel notch holds its key
//! wheel_gap_ms = 130        # key up between two notches (at most 2 notches wait)
//! kind.9 = boat             # vehicle kind byte -> section
//!
//! [groups]                  # names for lists of targets
//! @LS_UP = MOVE_UD*-1 MOVE_UP_ONLY
//!
//! [foot]                    # parent: [common]
//! W = @LS_UP                # key = targets
//! Space = JUMP DIVE_ASCEND
//! H = tap:OPEN_WHEEL_MENU   # on for tap_ms from the press, however long the key is held
//! J = tap(0-300):A tap(200-320):B   # timed: on from..to ms after the press
//! LShift =                  # empty: the key does nothing here (parents are not asked)
//!
//! [car : vehicle]           # parent named after the colon; `: -` for none
//! ```
//!
//! Targets: `ACTION` (the game's `INPUT_` name without the prefix; value 1), `ACTION*v` (value v,
//! e.g. `MOVE_UD*-1`), `@GROUP`, `pad:BUTTON` (the old way: presses a pad input; `A B X Y LB RB
//! LS RS UP DOWN LEFT RIGHT MENU VIEW LT RT LS_UP LS_DOWN LS_LEFT LS_RIGHT RS_UP RS_DOWN RS_LEFT RS_RIGHT`), any of them after
//! `tap:` or `tap(from-to):`. Values of one action from several keys add up (W and S cancel out).
//!
//! Lookup for a key: the [aim] section first while the aim key is held on foot, then the state's section
//! and its parents. The first section that names the key decides. A state without a section of
//! its own uses `vehicle` (any vehicle state) or `common`.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Mouse wheel notches, after the virtual keys.
pub const WHEEL_UP: u16 = 0x100;
pub const WHEEL_DOWN: u16 = 0x101;

/// Pad inputs for `pad:` targets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pad {
    /// The game's pad-writer button index (2..=15).
    Button(u32),
    LeftTrigger,
    RightTrigger,
    /// Left stick direction, game axes (up = y -1).
    LeftStick(f32, f32),
    /// Right stick direction (up = y -1, as the weapon wheel's pointer).
    RightStick(f32, f32),
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    /// Action name (no `INPUT_`), its index in the game's table once resolved, value.
    Action(String, Option<usize>, f32),
    Pad(Pad),
    /// A key pressed in the game's own input queue (an alias for a [native] key).
    Key(u16),
    /// `layer:name`: while on, the section `[name]` is looked at first.
    Layer(String),
    /// `level:+0.05` / `level:-0.05`: changes the throttle level by that much on each press (see
    /// [`LEVEL`]).
    Level(f32),
    /// `weapon:1`..`weapon:9` (a weapon slot: equips that slot's next item), `weapon:next` /
    /// `weapon:prev` (the next / previous weapon), on each press (weapons.rs).
    Weapon(WeaponOp),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeaponOp {
    Slot(u8),
    Next,
    Prev,
}

/// An action value of `*level` (e.g. `VEH_ACCELERATE*level`): the action gets the trigger pressure
/// meter's level (0 to 1, 1 to begin with) instead of a fixed value. The pressure key + the mouse
/// set it, `level:` targets step it; it stays where it is set.
pub const LEVEL: f32 = f32::INFINITY;

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub what: What,
    pub tap: bool,
    /// `tap(from-to):` ms after the press; (0, 0) = `tap:` (from the press for tap_ms).
    pub window: (u32, u32),
    /// `toggle:`: one press turns it on, the next off (off too when the player's state changes).
    pub toggle: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Section {
    pub name: String,
    pub parent: Option<String>,
    pub binds: Vec<(u16, Vec<Target>)>,
}

/// How the mouse turns the camera (`[mouse]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraMode {
    /// The mouse added into the cameras' own look input, inside their update (camera.rs).
    Native,
    /// The game's own camera heading / pitch requests (camera.rs).
    Direct,
    /// The look actions (`LOOK_LR` / `LOOK_UD`), as a stick would set them.
    Look,
    /// The mod leaves the mouse alone.
    Off,
}

impl CameraMode {
    pub fn name(self) -> &'static str {
        match self {
            CameraMode::Native => "native",
            CameraMode::Direct => "direct",
            CameraMode::Look => "look",
            CameraMode::Off => "off",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mouse {
    pub camera: CameraMode,
    pub sensitivity: f32,
    pub aim_sensitivity: f32,
    pub vehicle_sensitivity: f32,
    pub invert_y: bool,
    /// Zoomed aim (scopes) turns slower, by the field of view.
    pub zoom_scale: bool,
    /// How far the mouse moves the weapon-wheel pointer.
    pub wheel_sensitivity: f32,
    /// Vertical turning relative to horizontal (1 = the same).
    pub vertical_sensitivity: f32,
    /// Zero the look's stick ramp after each look update (camera.rs NO_COAST).
    pub no_coast: bool,
    /// Menus: the item under the pointer gets the focus (menu.rs).
    pub menu_hover: bool,
    /// Menus: a left click only goes through over an item the pointer can focus.
    pub menu_click_on_item: bool,
    /// Menus: the Windows cursor shown and let move (hosts hide it and pin it for the mouse look).
    pub menu_cursor: bool,
    /// The Windows cursor stays in the game's window while the game is in front (confine.rs).
    pub confine_cursor: bool,
    /// The plug-in's own menu pointer (when the host hides the cursor): share of the window per
    /// mouse count, x 1920.
    pub menu_pointer_speed: f32,
    /// Relative phone navigation. 0 leaves the phone's input alone.
    pub phone_navigation_sensitivity: f32,
    /// Vehicles: the follow camera's auto-center (camera.rs): 0 on (the game's), 1 off, 2 auto
    /// (held for a moment after the mouse moves).
    pub vehicle_auto_center: u8,
}

impl Default for Mouse {
    fn default() -> Self {
        Mouse {
            camera: CameraMode::Native,
            sensitivity: 1.0,
            aim_sensitivity: 0.7,
            vehicle_sensitivity: 1.0,
            invert_y: false,
            zoom_scale: true,
            wheel_sensitivity: 1.0,
            vertical_sensitivity: 1.0,
            no_coast: false,
            menu_hover: true,
            menu_click_on_item: true,
            menu_cursor: true,
            confine_cursor: true,
            menu_pointer_speed: 1.0,
            phone_navigation_sensitivity: 0.0,
            vehicle_auto_center: 1,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub sections: Vec<Section>,
    pub aim_key: Option<u16>,
    pub tap_ms: u64,
    pub wheel_ms: u64,
    pub wheel_gap_ms: u64,
    /// `host_pad = ignore`: while the plug-in is on, the pad input the host gives the game (its
    /// own keyboard / mouse to controller mapping, or a controller) is dropped, so keys act only
    /// as truekeys.ini says. `keep`: the host's pad counts too.
    pub host_pad_ignored: bool,
    /// `log_reads = on`: the run log says which actions the game starts / stops reading (finding
    /// what a new screen or minigame listens to).
    pub log_reads: bool,
    /// The trigger pressure meter's key: while held, the mouse's up / down sets the meter (and
    /// doesn't turn the camera). None: no meter (`*level` stays at full).
    pub pressure_key: Option<u16>,
    /// Mouse counts for the meter to go from empty to full.
    pub pressure_counts: f32,
    /// Show the game's toast about the pressure key on each load into the world (toast.rs).
    pub pressure_note: bool,
    /// The game runs under VODKA (set by the installer's VODKA option): its own keyboard and
    /// mouse mode is switched off in the bindings file it uses (vodka.rs).
    pub vodka: bool,
    /// Actions whose analog value the meter scales whatever presses them (native keys too).
    /// `*level` targets use the meter as their value already.
    pub pressure_actions: Vec<String>,
    /// The world map: W A S D pan speed (screen pixels per second).
    pub map_pan_speed: f32,
    /// The world map's cursor: screen pixels per mouse count (at 1920 x 1080).
    pub map_cursor_speed: f32,
    /// The world map: mouse counts the left button may move and still be a click (a waypoint), not a drag.
    pub map_click_slop: i32,
    /// F8 recordings also watch the equipped weapon with hardware watchpoints (devtools.rs).
    pub write_watch: bool,
    /// The world map: a drag moves the map the other way / the wheel zooms the other way.
    pub map_drag_invert: bool,
    pub map_wheel_invert: bool,
    /// Actions the mod also writes into the game's own rows (write-side test).
    pub write_actions: Vec<String>,
    /// Action whose whole object is dumped 80 ms into every key press (SNAP lines).
    pub snap_action: Option<String>,
    /// Diagnostics: log the game code that reads this action (callers.rs).
    pub caller_action: Option<String>,
    /// Action whose counters/flags/value get hardware write watchpoints (WATCH lines).
    pub watch_action: Option<String>,
    /// Action whose bindings are searched for once (SCAN lines).
    pub scan_action: Option<String>,
    /// Rebinds: (action, source u32 for the binding at action+0x28).
    pub rebind: Vec<(String, u32)>,
    /// Action whose pointers are searched for in all memory (MEMSCAN lines).
    pub memscan_action: Option<String>,
    /// (action, other action): the action's first live source entry copied from the other's.
    pub rebind_copy: Vec<(String, String)>,
    /// Actions pressed through the game's own input entry (0x1441CBF80) instead of injected.
    pub native_actions: Vec<String>,
    /// Native keyboard bindings: (action, key code). The game's own keyboard device is attached
    /// to the player's controls and the key is put into the action's live source list.
    pub keybind: Vec<(String, u16)>,
    /// Vehicle kind byte -> section name.
    pub kinds: Vec<(u8, String)>,
    pub mouse: Mouse,
}

impl Default for Config {
    fn default() -> Self {
        Config { sections: Vec::new(), aim_key: None, tap_ms: 120, wheel_ms: 120, wheel_gap_ms: 130, host_pad_ignored: true, log_reads: false, pressure_key: Some(0xA4), pressure_counts: 500.0, pressure_note: true, vodka: false, pressure_actions: Vec::new(), map_pan_speed: 600.0, map_cursor_speed: 1.0, map_click_slop: 30, write_watch: false, map_drag_invert: false, map_wheel_invert: false, write_actions: Vec::new(), snap_action: None, caller_action: None, watch_action: None, scan_action: None, rebind: Vec::new(), memscan_action: None, rebind_copy: Vec::new(), native_actions: Vec::new(), keybind: Vec::new(), kinds: Vec::new(), mouse: Mouse::default() }
    }
}

/// The ini name of a pad input.
pub fn pad_name(p: Pad) -> &'static str {
    PAD.iter().find(|(_, q)| *q == p).map_or("?", |(n, _)| n)
}

const PAD: &[(&str, Pad)] = &[
    ("LB", Pad::Button(0x2)),
    ("RB", Pad::Button(0x3)),
    ("Y", Pad::Button(0x4)),
    ("B", Pad::Button(0x5)),
    ("A", Pad::Button(0x6)),
    ("X", Pad::Button(0x7)),
    ("VIEW", Pad::Button(0x8)),
    ("LS", Pad::Button(0x9)),
    ("RS", Pad::Button(0xA)),
    ("MENU", Pad::Button(0xB)),
    ("UP", Pad::Button(0xC)),
    ("RIGHT", Pad::Button(0xD)),
    ("DOWN", Pad::Button(0xE)),
    ("LEFT", Pad::Button(0xF)),
    ("LT", Pad::LeftTrigger),
    ("RT", Pad::RightTrigger),
    ("LS_UP", Pad::LeftStick(0.0, -1.0)),
    ("LS_DOWN", Pad::LeftStick(0.0, 1.0)),
    ("LS_LEFT", Pad::LeftStick(-1.0, 0.0)),
    ("LS_RIGHT", Pad::LeftStick(1.0, 0.0)),
    ("RS_UP", Pad::RightStick(0.0, -1.0)),
    ("RS_DOWN", Pad::RightStick(0.0, 1.0)),
    ("RS_LEFT", Pad::RightStick(-1.0, 0.0)),
    ("RS_RIGHT", Pad::RightStick(1.0, 0.0)),
];

/// Key names (case does not matter) besides single letters/digits and F1-F24.
const KEYS: &[(&str, u16)] = &[
    ("Mouse1", 0x01),
    ("Mouse2", 0x02),
    ("Mouse3", 0x04),
    ("Mouse4", 0x05),
    ("Mouse5", 0x06),
    ("WheelUp", WHEEL_UP),
    ("WheelDown", WHEEL_DOWN),
    ("Backspace", 0x08),
    ("Tab", 0x09),
    ("Enter", 0x0D),
    ("Pause", 0x13),
    ("CapsLock", 0x14),
    ("Esc", 0x1B),
    ("Escape", 0x1B),
    ("Space", 0x20),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("End", 0x23),
    ("Home", 0x24),
    ("Left", 0x25),
    ("Up", 0x26),
    ("Right", 0x27),
    ("Down", 0x28),
    ("Insert", 0x2D),
    ("Delete", 0x2E),
    ("Num0", 0x60),
    ("Num1", 0x61),
    ("Num2", 0x62),
    ("Num3", 0x63),
    ("Num4", 0x64),
    ("Num5", 0x65),
    ("Num6", 0x66),
    ("Num7", 0x67),
    ("Num8", 0x68),
    ("Num9", 0x69),
    ("NumMul", 0x6A),
    ("NumAdd", 0x6B),
    ("NumSub", 0x6D),
    ("NumDecimal", 0x6E),
    ("NumDiv", 0x6F),
    ("LShift", 0xA0),
    ("RShift", 0xA1),
    ("LCtrl", 0xA2),
    ("RCtrl", 0xA3),
    ("LAlt", 0xA4),
    ("RAlt", 0xA5),
    ("Semicolon", 0xBA),
    ("Equals", 0xBB),
    ("Comma", 0xBC),
    ("Minus", 0xBD),
    ("Period", 0xBE),
    ("Slash", 0xBF),
    ("Grave", 0xC0),
    ("LBracket", 0xDB),
    ("Backslash", 0xDC),
    ("RBracket", 0xDD),
    ("Quote", 0xDE),
];

pub fn key_code(name: &str) -> Option<u16> {
    let name = name.trim();
    let b = name.as_bytes();
    if b.len() == 1 && b[0].is_ascii_alphanumeric() {
        return Some(u16::from(b[0].to_ascii_uppercase()));
    }
    if let Some(n) = name.strip_prefix(['F', 'f']).and_then(|n| n.parse::<u16>().ok()) {
        if (1..=24).contains(&n) {
            return Some(0x6F + n);
        }
    }
    KEYS.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|&(_, c)| c)
}

pub fn key_name(code: u16) -> String {
    match code {
        0x30..=0x39 | 0x41..=0x5A => String::from(char::from(code as u8)),
        0x70..=0x87 => alloc::format!("F{}", code - 0x6F),
        _ => KEYS.iter().find(|&&(_, c)| c == code).map_or_else(|| alloc::format!("vk{code:#x}"), |&(n, _)| String::from(n)),
    }
}

/// Mouse buttons (read from the OS, not the game's keyboard table).
pub fn is_mouse_button(code: u16) -> bool {
    matches!(code, 0x01 | 0x02 | 0x04 | 0x05 | 0x06)
}

fn parse_target(word: &str, groups: &[(String, Vec<Target>)], out: &mut Vec<Target>) -> Result<(), String> {
    if let Some(w) = word.strip_prefix("toggle:") {
        if w.starts_with("tap") || w.starts_with("toggle:") {
            return Err(alloc::format!("toggle: and tap: don't combine ({word})"));
        }
        let start = out.len();
        parse_target(w, groups, out)?;
        for t in &mut out[start..] {
            t.toggle = true;
        }
        return Ok(());
    }
    if let Some(step) = word.strip_prefix("level:") {
        let d = step.trim_start_matches('+').parse::<f32>().ok().filter(|d| d.is_finite() && *d != 0.0 && d.abs() <= 1.0);
        let d = d.ok_or_else(|| alloc::format!("bad level step in {word} (level:+0.05 or level:-0.05)"))?;
        out.push(Target { what: What::Level(d), tap: false, window: (0, 0), toggle: false });
        return Ok(());
    }
    if let Some(w) = word.strip_prefix("weapon:") {
        let op = match w.to_ascii_lowercase().as_str() {
            "next" => WeaponOp::Next,
            "prev" => WeaponOp::Prev,
            n => match n.parse::<u8>() {
                Ok(k @ 1..=9) => WeaponOp::Slot(k),
                _ => return Err(alloc::format!("bad weapon target {word} (weapon:1 to weapon:9, weapon:next, weapon:prev)")),
            },
        };
        out.push(Target { what: What::Weapon(op), tap: false, window: (0, 0), toggle: false });
        return Ok(());
    }
    if let Some(name) = word.strip_prefix("layer:") {
        if name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-') {
            return Err(alloc::format!("bad layer name in {word}"));
        }
        out.push(Target { what: What::Layer(name.to_ascii_lowercase()), tap: false, window: (0, 0), toggle: false });
        return Ok(());
    }
    let (tap, window, word) = if let Some(w) = word.strip_prefix("tap:") {
        (true, (0, 0), w)
    } else if let Some((times, w)) = word.strip_prefix("tap(").and_then(|r| r.split_once("):")) {
        let bad = || alloc::format!("bad tap times in {word} (tap(from-to): in ms, from < to)");
        let (from, to) = times.split_once('-').ok_or_else(bad)?;
        let (from, to) = (from.trim().parse::<u32>().map_err(|_| bad())?, to.trim().parse::<u32>().map_err(|_| bad())?);
        if from >= to {
            return Err(bad());
        }
        (true, (from, to), w)
    } else {
        (false, (0, 0), word)
    };
    if let Some(g) = word.strip_prefix('@') {
        let list = groups
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(g))
            .ok_or_else(|| alloc::format!("unknown group @{g}"))?;
        for t in &list.1 {
            out.push(Target { what: t.what.clone(), tap: tap || t.tap, window: if tap { window } else { t.window }, toggle: t.toggle });
        }
        return Ok(());
    }
    if let Some(kname) = word.strip_prefix("key:") {
        let code = key_code(kname).ok_or_else(|| alloc::format!("unknown key {kname}"))?;
        out.push(Target { what: What::Key(code), tap, window, toggle: false });
        return Ok(());
    }
    if let Some(p) = word.strip_prefix("pad:") {
        let pad = PAD
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(p))
            .ok_or_else(|| alloc::format!("unknown pad input {p}"))?;
        out.push(Target { what: What::Pad(pad.1), tap, window, toggle: false });
        return Ok(());
    }
    let (name, value) = match word.split_once('*') {
        Some((n, "level")) => (n, LEVEL),
        Some((n, v)) => (n, v.parse::<f32>().map_err(|_| alloc::format!("bad value in {word}"))?),
        None => (word, 1.0),
    };
    let name = name.strip_prefix("INPUT_").unwrap_or(name);
    if name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
        return Err(alloc::format!("bad action name {word}"));
    }
    out.push(Target { what: What::Action(name.to_ascii_uppercase(), None, value), tap, window, toggle: false });
    Ok(())
}

fn words(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| c.is_whitespace() || c == ',').filter(|w| !w.is_empty())
}

fn strip_comment(line: &str) -> &str {
    match line.find('#') {
        Some(i) => &line[..i],
        None => line,
    }
}

impl Config {
    /// The configuration in `text`, and one note per line not understood ("line N: why"). Lines
    /// not understood are left out; everything else still applies.
    pub fn parse(text: &str) -> (Config, Vec<String>) {
        let mut cfg = Config::default();
        let mut notes = Vec::new();
        // Groups first, so a binding can use a group defined further down.
        let mut groups: Vec<(String, Vec<Target>)> = Vec::new();
        let mut section = String::new();
        for (n, raw) in text.lines().enumerate() {
            let line = strip_comment(raw).trim();
            if let Some(h) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = String::from(h.split(':').next().unwrap_or("").trim());
                continue;
            }
            if section != "groups" || line.is_empty() {
                continue;
            }
            let Some((name, rest)) = line.split_once('=') else {
                notes.push(alloc::format!("line {}: expected @name = targets", n + 1));
                continue;
            };
            let name = name.trim().trim_start_matches('@');
            let mut list = Vec::new();
            for w in words(rest) {
                if let Err(e) = parse_target(w, &groups, &mut list) {
                    notes.push(alloc::format!("line {}: {e}", n + 1));
                }
            }
            groups.push((String::from(name), list));
        }
        let mut current: Option<usize> = None;
        let mut in_other = false;
        // Sections that name their parent (a missing implicit [common] is fine).
        let mut explicit: Vec<String> = Vec::new();
        for (n, raw) in text.lines().enumerate() {
            let line = strip_comment(raw).trim();
            if line.is_empty() {
                continue;
            }
            if let Some(h) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                let (name, parent) = match h.split_once(':') {
                    Some((a, b)) => (a.trim(), Some(b.trim())),
                    None => (h.trim(), None),
                };
                in_other = name == "options" || name == "groups" || name == "mouse" || name == "native";
                current = None;
                if in_other {
                    if name == "options" {
                        current = None;
                    }
                    section = String::from(name);
                    continue;
                }
                section = String::from(name);
                if parent.is_some() {
                    explicit.push(String::from(name));
                }
                let parent = match parent {
                    Some("-") | Some("") => None,
                    Some(p) => Some(String::from(p)),
                    None if name == "common" => None,
                    None => Some(String::from("common")),
                };
                if let Some(i) = cfg.sections.iter().position(|s| s.name == name) {
                    cfg.sections[i].parent = parent;
                    current = Some(i);
                } else {
                    cfg.sections.push(Section { name: String::from(name), parent, binds: Vec::new() });
                    current = Some(cfg.sections.len() - 1);
                }
                continue;
            }
            let Some((lhs, rhs)) = line.split_once('=') else {
                notes.push(alloc::format!("line {}: expected key = targets", n + 1));
                continue;
            };
            let (lhs, rhs) = (lhs.trim(), rhs.trim());
            if in_other {
                let r = match section.as_str() {
                    "options" => cfg.option(lhs, rhs),
                    "mouse" => cfg.mouse_option(lhs, rhs),
                    "native" => match key_code(lhs) {
                        Some(code) => {
                            for w in rhs.split(|c: char| c.is_whitespace() || c == ',').filter(|w| !w.is_empty()) {
                                cfg.keybind.push((w.trim_start_matches("INPUT_").to_uppercase(), code));
                            }
                            Ok(())
                        }
                        None => Err(alloc::format!("unknown key {lhs}")),
                    },
                    _ => Ok(()),
                };
                if let Err(e) = r {
                    notes.push(alloc::format!("line {}: {e}", n + 1));
                }
                continue;
            }
            let Some(sec) = current else {
                notes.push(alloc::format!("line {}: binding outside a section", n + 1));
                continue;
            };
            let Some(code) = key_code(lhs) else {
                notes.push(alloc::format!("line {}: unknown key {lhs}", n + 1));
                continue;
            };
            let mut targets = Vec::new();
            for w in words(rhs) {
                if let Err(e) = parse_target(w, &groups, &mut targets) {
                    notes.push(alloc::format!("line {}: {e}", n + 1));
                }
            }
            let binds = &mut cfg.sections[sec].binds;
            match binds.iter_mut().find(|(c, _)| *c == code) {
                Some(b) => b.1 = targets,
                None => binds.push((code, targets)),
            }
        }
        for s in &cfg.sections {
            if let Some(p) = &s.parent {
                if explicit.contains(&s.name) && !cfg.sections.iter().any(|o| &o.name == p) {
                    notes.push(alloc::format!("[{}]: parent [{}] does not exist", s.name, p));
                }
            }
        }
        (cfg, notes)
    }

    fn option(&mut self, key: &str, value: &str) -> Result<(), String> {
        let ms = || value.parse::<u64>().map_err(|_| alloc::format!("{key}: expected milliseconds"));
        match key {
            "aim_key" if value.is_empty() => self.aim_key = None,
            "aim_key" => self.aim_key = Some(key_code(value).ok_or_else(|| alloc::format!("unknown key {value}"))?),
            "tap_ms" => self.tap_ms = ms()?,
            "wheel_ms" => self.wheel_ms = ms()?,
            "wheel_gap_ms" => self.wheel_gap_ms = ms()?,
            // Gone (the throttle level is the pressure meter now, which stays where it is set);
            // still read so older files load without a note.
            "throttle_reset_ms" => {
                ms()?;
            }
            "pressure_key" if value.is_empty() => self.pressure_key = None,
            "pressure_key" => self.pressure_key = Some(key_code(value).ok_or_else(|| alloc::format!("unknown key {value}"))?),
            "pressure_counts" => {
                self.pressure_counts = value.parse::<f32>().ok().filter(|v| v.is_finite() && (20.0..=20_000.0).contains(v)).ok_or_else(|| alloc::format!("{key}: expected 20-20000 mouse counts"))?
            }
            "pressure_note" => {
                self.pressure_note = match value.to_ascii_lowercase().as_str() {
                    "on" => true,
                    "off" => false,
                    _ => return Err(alloc::format!("pressure_note: expected on or off, not {value}")),
                }
            }
            "vodka" => {
                self.vodka = match value.to_ascii_lowercase().as_str() {
                    "on" => true,
                    "off" => false,
                    _ => return Err(alloc::format!("vodka: expected on or off, not {value}")),
                }
            }
            "pressure_actions" => {
                self.pressure_actions = value
                    .split(|c: char| c.is_whitespace() || c == ',')
                    .filter(|w| !w.is_empty())
                    .map(|w| w.trim_start_matches("INPUT_").to_uppercase())
                    .collect()
            }
            "map_pan_speed" | "map_cursor_speed" => {
                let v = value.parse::<f32>().ok().filter(|v| v.is_finite() && *v > 0.0).ok_or_else(|| alloc::format!("{key}: expected a number above 0"))?;
                match key {
                    "map_pan_speed" => self.map_pan_speed = v,
                    _ => self.map_cursor_speed = v,
                }
            }
            "map_click_slop" => self.map_click_slop = value.parse::<i32>().ok().filter(|v| (0..=200).contains(v)).ok_or_else(|| alloc::format!("{key}: expected 0-200"))?,
            "write_watch" => {
                self.write_watch = match value.to_ascii_lowercase().as_str() {
                    "on" | "true" | "1" => true,
                    "off" | "false" | "0" => false,
                    _ => return Err(alloc::format!("write_watch: expected on or off")),
                }
            }
            "map_drag_invert" | "map_wheel_invert" => {
                let on = match value.to_ascii_lowercase().as_str() {
                    "on" | "true" | "1" | "yes" => true,
                    "off" | "false" | "0" | "no" => false,
                    _ => return Err(alloc::format!("{key}: expected on or off")),
                };
                if key == "map_drag_invert" { self.map_drag_invert = on } else { self.map_wheel_invert = on }
            }
            "log_reads" => {
                self.log_reads = match value.to_ascii_lowercase().as_str() {
                    "on" | "true" | "1" => true,
                    "off" | "false" | "0" => false,
                    _ => return Err(alloc::format!("log_reads: expected on or off, not {value}")),
                }
            }
            "host_pad" => {
                self.host_pad_ignored = match value.to_ascii_lowercase().as_str() {
                    "ignore" | "off" => true,
                    "keep" | "on" => false,
                    _ => return Err(alloc::format!("host_pad: expected ignore or keep, not {value}")),
                }
            }
            "memscan_action" if value.is_empty() => self.memscan_action = None,
            "memscan_action" => self.memscan_action = Some(value.trim_start_matches("INPUT_").to_uppercase()),
            "keybind" => {
                self.keybind.clear();
                for w in value.split_whitespace() {
                    let (a, kname) = w.split_once(':').ok_or_else(|| alloc::format!("keybind: expected ACTION:Key, got {w}"))?;
                    let code = key_code(kname).ok_or_else(|| alloc::format!("keybind: unknown key {kname}"))?;
                    self.keybind.push((a.trim_start_matches("INPUT_").to_uppercase(), code));
                }
            }
            "native_actions" => {
                self.native_actions = value
                    .split(|c: char| c.is_whitespace() || c == ',')
                    .filter(|w| !w.is_empty())
                    .map(|w| w.trim_start_matches("INPUT_").to_uppercase())
                    .collect()
            }
            "rebind_copy" => {
                self.rebind_copy.clear();
                for w in value.split_whitespace() {
                    let (a, b) = w.split_once('=').ok_or_else(|| alloc::format!("rebind_copy: expected ACTION=OTHER, got {w}"))?;
                    self.rebind_copy.push((a.trim_start_matches("INPUT_").to_uppercase(), b.trim_start_matches("INPUT_").to_uppercase()));
                }
            }
            "rebind" => {
                self.rebind.clear();
                for w in value.split_whitespace() {
                    let (a, v) = w.split_once(':').ok_or_else(|| alloc::format!("rebind: expected ACTION:0xSOURCE, got {w}"))?;
                    let v = u32::from_str_radix(v.trim_start_matches("0x"), 16).map_err(|_| alloc::format!("rebind: bad source {v}"))?;
                    self.rebind.push((a.trim_start_matches("INPUT_").to_uppercase(), v));
                }
            }
            "scan_action" if value.is_empty() => self.scan_action = None,
            "scan_action" => self.scan_action = Some(value.trim_start_matches("INPUT_").to_uppercase()),
            "watch_action" if value.is_empty() => self.watch_action = None,
            "watch_action" => self.watch_action = Some(value.trim_start_matches("INPUT_").to_uppercase()),
            "caller_action" if value.is_empty() => self.caller_action = None,
            "caller_action" => self.caller_action = Some(value.trim_start_matches("INPUT_").to_uppercase()),
            "snap_action" if value.is_empty() => self.snap_action = None,
            "snap_action" => self.snap_action = Some(value.trim_start_matches("INPUT_").to_uppercase()),
            "write_actions" => {
                self.write_actions = value
                    .split(|c: char| c.is_whitespace() || c == ',')
                    .filter(|w| !w.is_empty())
                    .map(|w| w.trim_start_matches("INPUT_").to_uppercase())
                    .collect()
            }
            k if k.starts_with("kind.") => {
                let kind = k[5..].parse::<u8>().map_err(|_| alloc::format!("{k}: expected kind.<0-255>"))?;
                self.kinds.retain(|(n, _)| *n != kind);
                self.kinds.push((kind, String::from(value)));
            }
            _ => return Err(alloc::format!("unknown option {key}")),
        }
        Ok(())
    }

    fn mouse_option(&mut self, key: &str, value: &str) -> Result<(), String> {
        let num = |lo: f32, hi: f32| {
            value
                .parse::<f32>()
                .ok()
                .filter(|v| v.is_finite() && (lo..=hi).contains(v))
                .ok_or_else(|| alloc::format!("{key}: expected a number {lo}-{hi}"))
        };
        let flag = || match value.to_ascii_lowercase().as_str() {
            "true" | "on" | "yes" | "1" => Ok(true),
            "false" | "off" | "no" | "0" => Ok(false),
            _ => Err(alloc::format!("{key}: expected true or false")),
        };
        let m = &mut self.mouse;
        match key {
            "camera" => {
                m.camera = match value {
                    "native" => CameraMode::Native,
                    "direct" => CameraMode::Direct,
                    "look" => CameraMode::Look,
                    "off" => CameraMode::Off,
                    _ => return Err(String::from("camera: expected native, direct, look or off")),
                }
            }
            "sensitivity" => m.sensitivity = num(0.05, 10.0)?,
            "aim_sensitivity" => m.aim_sensitivity = num(0.05, 10.0)?,
            "vehicle_sensitivity" => m.vehicle_sensitivity = num(0.05, 10.0)?,
            "wheel_sensitivity" => m.wheel_sensitivity = num(0.05, 10.0)?,
            "invert_y" => m.invert_y = flag()?,
            "vertical_sensitivity" => m.vertical_sensitivity = num(0.05, 10.0)?,
            "no_coast" => m.no_coast = flag()?,
            "menu_hover" => m.menu_hover = flag()?,
            "menu_click_on_item" => m.menu_click_on_item = flag()?,
            "menu_cursor" => m.menu_cursor = flag()?,
            "confine_cursor" => m.confine_cursor = flag()?,
            "menu_pointer_speed" => m.menu_pointer_speed = num(0.05, 10.0)?,
            "phone_navigation_sensitivity" => m.phone_navigation_sensitivity = num(0.0, 4.0)?,
            "zoom_scale" => m.zoom_scale = flag()?,
            "vehicle_auto_center" => {
                m.vehicle_auto_center = match value.to_ascii_lowercase().as_str() {
                    "on" | "true" | "1" | "yes" => 0,
                    "off" | "false" | "0" | "no" => 1,
                    "auto" => 2,
                    _ => return Err(alloc::format!("{key}: expected on, off or auto")),
                }
            }
            _ => return Err(alloc::format!("unknown mouse setting {key}")),
        }
        Ok(())
    }

    fn index(&self, name: &str) -> Option<usize> {
        self.sections.iter().position(|s| s.name == name)
    }

    /// The section name for a vehicle kind byte, if the file names one.
    pub fn kind_section(&self, kind: u8) -> Option<&str> {
        self.kinds.iter().find(|(k, _)| *k == kind).map(|(_, s)| s.as_str())
    }

    /// Sections asked for a key in `state`, in order.
    pub fn chain(&self, state: &str, aim: bool) -> Vec<usize> {
        let mut out = Vec::new();
        if aim && state == "foot" {
            if let Some(i) = self.index("aim") {
                out.push(i);
            }
        }
        let vehicle_state = !matches!(state, "foot" | "menu" | "common");
        let start = self
            .index(state)
            .or_else(|| if vehicle_state { self.index("vehicle") } else { None })
            .or_else(|| if state == "menu" { None } else { self.index("common") });
        let mut at = start;
        while let Some(i) = at {
            if out.contains(&i) || out.len() > 12 {
                break;
            }
            out.push(i);
            at = self.sections[i].parent.as_deref().and_then(|p| self.index(p));
        }
        out
    }

    /// `chain` with the layers the held keys bring in front, and those layers' names (`on`: the
    /// layers already in it). A held layer's own keys can bring further ones, as a toggled layer's
    /// can (on foot: Left held = [radio], whose Mouse2 = layer:radio_tabs), so this looks again
    /// until no key adds one.
    pub fn with_held_layers(&self, mut chain: Vec<usize>, on: &[String], held: &[u16]) -> (Vec<usize>, Vec<String>) {
        let mut names: Vec<String> = Vec::new();
        loop {
            let before = names.len();
            for &c in held {
                for t in self.lookup(&chain, c).unwrap_or_default() {
                    if let (What::Layer(n), false) = (&t.what, t.toggle) {
                        if !on.contains(n) && !names.contains(n) {
                            names.push(n.clone());
                        }
                    }
                }
            }
            if names.len() == before {
                return (chain, names);
            }
            for n in &names[before..] {
                chain = self.with_layer(chain, n);
            }
        }
    }

    /// The mouse button of `down` (held for the game now) that `key` would let go of by opening
    /// [talk], whose clicks are the replies. Only that layer: the radio menu's Mouse2 is meant to
    /// take over a button that is already held.
    pub fn talk_takes(&self, chain: &[usize], key: u16, down: &[u16]) -> Option<u16> {
        let opens = self.lookup(chain, key)?.iter().any(|t| !t.toggle && matches!(&t.what, What::Layer(n) if n == "talk"));
        down.iter().copied().find(|&c| opens && c != key && is_mouse_button(c) && self.binds_in("talk", c))
    }

    /// `chain` with the [wheel] section in front (used while a key holds the pad's LB, the weapon
    /// wheel button), if the file has one.
    pub fn with_wheel(&self, mut chain: Vec<usize>) -> Vec<usize> {
        if let Some(i) = self.index("wheel") {
            chain.retain(|&c| c != i);
            chain.insert(0, i);
        }
        chain
    }

    /// Whether the file has a section `name`.
    pub fn has_section(&self, name: &str) -> bool {
        self.index(name).is_some()
    }

    /// Whether the section `name` binds `key` itself.
    pub fn binds_in(&self, name: &str, key: u16) -> bool {
        self.index(name).is_some_and(|i| self.sections[i].binds.iter().any(|(c, _)| *c == key))
    }

    /// `chain` with the section `name` in front (a `layer:` that is on), if the file has one.
    pub fn with_layer(&self, mut chain: Vec<usize>, name: &str) -> Vec<usize> {
        if let Some(i) = self.index(name) {
            chain.retain(|&c| c != i);
            chain.insert(0, i);
        }
        chain
    }

    /// Whether `targets` hold the pad's LB (the weapon wheel button) while the key is down.
    pub fn holds_wheel(targets: &[Target]) -> bool {
        targets.iter().any(|t| {
            !t.tap
                && match &t.what {
                    What::Pad(p) => *p == Pad::Button(0x2),
                    What::Key(_) | What::Layer(_) | What::Level(_) | What::Weapon(_) => false,
                    What::Action(n, _, _) => n == "OPEN_WHEEL_MENU",
                }
        })
    }

    /// What `key` does with the sections in `chain` (None: no section names it).
    pub fn lookup<'a>(&'a self, chain: &[usize], key: u16) -> Option<&'a [Target]> {
        for &i in chain {
            if let Some((_, t)) = self.sections[i].binds.iter().find(|(c, _)| *c == key) {
                return Some(t);
            }
        }
        None
    }

    /// Every key named anywhere (the keys worth polling).
    pub fn keys(&self) -> Vec<u16> {
        let mut v: Vec<u16> = self.sections.iter().flat_map(|s| s.binds.iter().map(|(c, _)| *c)).collect();
        if let Some(a) = self.aim_key {
            v.push(a);
        }
        if let Some(p) = self.pressure_key {
            v.push(p);
        }
        v.extend(self.keybind.iter().map(|(_, c)| *c));
        v.sort_unstable();
        v.dedup();
        v
    }

    /// Fills in action indexes with `find` (name -> index); returns the names it could not find.
    pub fn resolve(&mut self, find: impl Fn(&str) -> Option<usize>) -> Vec<String> {
        let mut missing = Vec::new();
        for s in &mut self.sections {
            for (_, targets) in &mut s.binds {
                for t in targets {
                    if let What::Action(name, id, _) = &mut t.what {
                        *id = find(name);
                        if id.is_none() && !missing.contains(name) {
                            missing.push(name.clone());
                        }
                    }
                }
            }
        }
        missing
    }

    pub fn uses_pad(&self) -> bool {
        self.sections
            .iter()
            .any(|s| s.binds.iter().any(|(_, t)| t.iter().any(|t| matches!(t.what, What::Pad(_)))))
    }

    pub fn summary(&self) -> String {
        let mut s = String::new();
        for sec in &self.sections {
            let _ = core::fmt::Write::write_fmt(
                &mut s,
                format_args!(
                    "[{}{}] {} keys; ",
                    sec.name,
                    sec.parent.as_deref().map(|p| alloc::format!(" : {p}")).unwrap_or_default(),
                    sec.binds.len()
                ),
            );
        }
        s.trim_end_matches("; ").to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
[options]
aim_key = Mouse2
tap_ms = 90
kind.9 = boat

[foot]
W = @LS_UP
Space = JUMP, DIVE_ASCEND
H = tap:OPEN_WHEEL_MENU
LShift =
Q = pad:RB

[groups]
@LS_UP = MOVE_UD*-1 MOVE_UP_ONLY

[common]
Esc = FRONTEND_PAUSE
LShift = SPRINT

[vehicle]
W = VEH_ACCELERATE

[car : vehicle]
Space = VEH_HANDBRAKE

[aim : -]
WheelUp = SNIPER_ZOOM_IN_SECONDARY
"#;

    #[test]
    fn pressure_options() {
        let (c, notes) = Config::parse("[options]\nthrottle_reset_ms = 2000\n");
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(c.pressure_key, Some(0xA4), "LAlt unless the file says otherwise");
        assert!(c.keys().contains(&0xA4));
        let (c, notes) = Config::parse("[options]\npressure_key = RAlt\npressure_counts = 800\npressure_actions = INPUT_SCRIPT_RT, script_lt\n");
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(c.pressure_key, Some(0xA5));
        assert_eq!(c.pressure_counts, 800.0);
        assert_eq!(c.pressure_actions, ["SCRIPT_RT", "SCRIPT_LT"]);
        assert!(c.pressure_note, "on unless the file says otherwise");
        assert!(!Config::parse("[options]\npressure_note = off\n").0.pressure_note);
        assert!(!c.vodka, "off unless the installer's VODKA option set it");
        assert!(Config::parse("[options]\nvodka = on\n").0.vodka);
        let (c, _) = Config::parse("[options]\npressure_key =\n");
        assert_eq!(c.pressure_key, None);
        let (_, notes) = Config::parse("[options]\npressure_counts = 0\n");
        assert_eq!(notes.len(), 1);
    }

    #[test]
    fn parses_sections_groups_and_options() {
        let (c, notes) = Config::parse(SAMPLE);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(c.aim_key, Some(0x02));
        assert_eq!(c.tap_ms, 90);
        assert_eq!(c.kind_section(9), Some("boat"));
        let foot = c.chain("foot", false);
        let w = c.lookup(&foot, key_code("W").unwrap()).unwrap();
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].what, What::Action("MOVE_UD".into(), None, -1.0));
        assert!(c.lookup(&foot, key_code("H").unwrap()).unwrap()[0].tap);
        // Empty binding stops the lookup: LShift does nothing on foot although [common] binds it.
        assert_eq!(c.lookup(&foot, 0xA0), Some(&[][..]));
        assert_eq!(c.lookup(&foot, 0x1B).unwrap()[0].what, What::Action("FRONTEND_PAUSE".into(), None, 1.0));
        assert_eq!(c.lookup(&foot, key_code("Q").unwrap()).unwrap()[0].what, What::Pad(Pad::Button(3)));
        assert!(c.uses_pad());
    }

    #[test]
    fn chain_falls_back_and_overlays_aim() {
        let (c, _) = Config::parse(SAMPLE);
        let names = |v: Vec<usize>| v.into_iter().map(|i| c.sections[i].name.clone()).collect::<Vec<_>>();
        assert_eq!(names(c.chain("car", false)), ["car", "vehicle", "common"]);
        assert_eq!(names(c.chain("heli", false)), ["vehicle", "common"]);
        assert_eq!(names(c.chain("foot", true)), ["aim", "foot", "common"]);
        assert_eq!(names(c.chain("car", true)), ["car", "vehicle", "common"]);
        assert_eq!(names(c.chain("menu", false)), Vec::<String>::new());
        let car = c.chain("car", false);
        assert_eq!(c.lookup(&car, 0x1B).unwrap()[0].what, What::Action("FRONTEND_PAUSE".into(), None, 1.0));
    }

    #[test]
    fn notes_bad_lines_and_keeps_the_rest() {
        let (c, notes) = Config::parse("[foot]\nW = MOVE_UD*x\nNotAKey = JUMP\nSpace = JUMP @nope\n");
        assert_eq!(notes.len(), 3, "{notes:?}");
        let foot = c.chain("foot", false);
        assert_eq!(c.lookup(&foot, 0x20).unwrap().len(), 1);
    }

    #[test]
    fn timed_taps_parse() {
        let (c, notes) = Config::parse("[car]\nPeriod = tap(0-700):JUMP tap(450-570):DIVE tap:JUMP\n");
        assert!(notes.is_empty(), "{notes:?}");
        let t = c.lookup(&c.chain("car", false), key_code("Period").unwrap()).unwrap();
        assert_eq!((t[0].tap, t[0].window, &t[0].what), (true, (0, 700), &What::Action("JUMP".into(), None, 1.0)));
        assert_eq!((t[1].tap, t[1].window), (true, (450, 570)));
        assert_eq!((t[2].tap, t[2].window), (true, (0, 0)));
        let (_, notes) = Config::parse("[car]\nPeriod = tap(500-400):JUMP tap(x-1):JUMP tap(1-2:JUMP\n");
        assert_eq!(notes.len(), 3, "{notes:?}"); // one note per bad word
    }

    #[test]
    fn level_parses() {
        let (c, notes) = Config::parse("[car]\nW = VEH_ACCELERATE*level layer:throttle\n[throttle : -]\nWheelUp = level:+0.05\nWheelDown = level:-0.05\n");
        assert!(notes.is_empty(), "{notes:?}");
        let w = c.lookup(&c.chain("car", false), key_code("W").unwrap()).unwrap();
        assert_eq!(w[0].what, What::Action("VEH_ACCELERATE".into(), None, LEVEL));
        let chain = c.with_layer(c.chain("car", false), "throttle");
        let down = c.lookup(&chain, WHEEL_DOWN).unwrap();
        assert_eq!(down[0].what, What::Level(-0.05));
        let (_, notes) = Config::parse("[car]\nW = level:0 level:x level:+2\n");
        assert_eq!(notes.len(), 3, "{notes:?}");
    }

    #[test]
    fn talk_leaves_a_mouse_button_held_before_it() {
        let (c, _) = Config::parse(include_str!("../../../config/truekeys.ini"));
        let key = |n: &str| key_code(n).unwrap();
        let (e, rmb) = (key("E"), key("Mouse2"));
        // In a taxi: right mouse button (the driver's options), then E (skip the ride) (#43).
        for state in ["passenger", "car"] {
            let chain = c.chain(state, false);
            assert_eq!(c.talk_takes(&chain, e, &[rmb]), Some(rmb));
            // E first: the clicks after it are the replies.
            assert_eq!(c.talk_takes(&chain, e, &[]), None);
            assert_eq!(c.talk_takes(&chain, key("W"), &[rmb]), None);
            assert_eq!(c.with_held_layers(chain, &[], &[e]).1, ["talk"]);
        }
        // G talks to the driver there, as on foot; H is the negative reply.
        for (k, action) in [("G", "INTERACT_LOCKON_POS"), ("H", "INTERACT_LOCKON_NEG")] {
            let targets = c.lookup(&c.chain("passenger", false), key(k)).unwrap();
            assert!(targets.iter().any(|t| matches!(&t.what, What::Action(n, ..) if n == action)), "{k}");
        }
        // On foot: the radio menu still takes the aim button over, and E has no layer.
        let foot = c.chain("foot", true);
        assert_eq!(c.talk_takes(&foot, key("Left"), &[rmb]), None);
        assert_eq!(c.talk_takes(&foot, e, &[rmb]), None);
    }

    #[test]
    fn foot_radio_rail_with_the_aim_key_held() {
        let (c, _) = Config::parse(include_str!("../../../config/truekeys.ini"));
        let key = |n: &str| key_code(n).unwrap();
        let what = |chain: &[usize], n: &str| -> Vec<What> {
            c.lookup(chain, key(n)).unwrap_or_default().iter().map(|t| t.what.clone()).collect()
        };
        // Right click on foot is the aim key too; whichever order the keys come in.
        for held in [[key("Left"), key("Mouse2")], [key("Mouse2"), key("Left")]] {
            let (chain, names) = c.with_held_layers(c.chain("foot", true), &[], &held);
            assert_eq!(names, ["radio", "radio_tabs"]);
            assert!(what(&chain, "Left").contains(&What::Key(key("F15"))));
            assert!(matches!(&what(&chain, "WheelUp")[0], What::Action(n, ..) if n == "HUD_QUICK_SELECT_STICK_UP"));
        }
        // Without it: the stations. Aiming alone: X switches shoulder and the wheel zooms.
        let (chain, names) = c.with_held_layers(c.chain("foot", false), &[], &[key("Left")]);
        assert_eq!(names, ["radio"]);
        assert!(matches!(&what(&chain, "WheelUp")[0], What::Action(n, ..) if n == "HUD_QUICK_SELECT_AUDIO_SELECTION_PREV"));
        let (chain, names) = c.with_held_layers(c.chain("foot", true), &[], &[key("Mouse2")]);
        assert!(names.is_empty());
        assert_eq!(what(&chain, "X"), [What::Key(key("F16"))]);
        let shoulder: Vec<u16> = c.keybind.iter().filter(|(a, _)| a == "SWITCH_SHOULDER").map(|&(_, k)| k).collect();
        assert_eq!(shoulder, [key("F16")]);
        // The zoom only takes a native key: the wheel presses it, and no other key has it (#22).
        for (wheel, spare, action) in [("WheelUp", "F17", "SNIPER_ZOOM_IN_SECONDARY"), ("WheelDown", "F18", "SNIPER_ZOOM_OUT_SECONDARY")] {
            assert_eq!(what(&chain, wheel)[0], What::Key(key(spare)));
            let on: Vec<u16> = c.keybind.iter().filter(|(a, _)| a == action).map(|&(_, k)| k).collect();
            assert_eq!(on, [key(spare)]);
        }
        // Aim down the sight: its own native key, pressed by V and the wheel up while aiming; Shift
        // is sprint only, so sprint starts while aiming. V's camera view is a spare key, so V while
        // aiming doesn't switch the camera too.
        let on = |action: &str| -> Vec<u16> { c.keybind.iter().filter(|(a, _)| a == action).map(|&(_, k)| k).collect() };
        assert_eq!(on("ACCURATE_AIM"), [key("F19")]);
        assert_eq!(on("NEXT_CAMERA"), [key("F20")]);
        assert_eq!(on("SPRINT"), [key("LShift")]);
        assert_eq!(what(&chain, "V"), [What::Key(key("F19"))]);
        let up = c.lookup(&chain, key("WheelUp")).unwrap();
        assert!(up.iter().any(|t| t.tap && t.what == What::Key(key("F19"))));
        assert_eq!(what(&chain, "LShift"), []);
        let (foot, _) = c.with_held_layers(c.chain("foot", false), &[], &[]);
        assert_eq!(what(&foot, "V"), [What::Key(key("F20"))]);
    }

    #[test]
    fn toggle_and_layer_parse() {
        let (c, notes) = Config::parse("[car]\nQ = toggle:key:F15 toggle:layer:radio\n[radio : -]\nMouse1 = JUMP\n");
        assert!(notes.is_empty(), "{notes:?}");
        let t = c.lookup(&c.chain("car", false), key_code("Q").unwrap()).unwrap();
        assert_eq!((&t[0].what, t[0].toggle, t[0].tap), (&What::Key(0x7E), true, false));
        assert_eq!((&t[1].what, t[1].toggle), (&What::Layer("radio".into()), true));
        let chain = c.with_layer(c.chain("car", false), "radio");
        assert!(c.lookup(&chain, 0x01).is_some());
        assert!(c.lookup(&c.chain("car", false), 0x01).is_none());
        let (_, notes) = Config::parse("[car]\nQ = toggle:tap:JUMP layer:\n");
        assert_eq!(notes.len(), 2, "{notes:?}");
    }

    #[test]
    fn default_file_parses_cleanly() {
        let (c, notes) = Config::parse(include_str!("../../../config/truekeys.ini"));
        assert!(notes.is_empty(), "{notes:?}");
        for state in ["foot", "car", "motorbike", "bicycle", "boat", "heli", "plane", "passenger", "menu"] {
            assert!(!c.chain(state, false).is_empty(), "{state}");
        }
    }

    #[test]
    fn dpad_holds_have_both_halves() {
        // The phone and the radar: tap and hold on one key each, natively (the holds' hidden
        // mappings follow these actions' keys in the plug-in); neither key presses an arrow, and
        // the arrows don't press them.
        let (c, _) = Config::parse(include_str!("../../../config/truekeys.ini"));
        let (n, z) = (key_code("N").unwrap(), key_code("Z").unwrap());
        let on = |a: &str, k: u16| c.keybind.iter().any(|(n, kk)| n == a && *kk == k);
        assert!(on("PHONE", n), "PHONE on N");
        assert!(["SELECT_RADAR_MODE", "MAINTAIN_RADAR_MODE", "REVEAL_HUD"].iter().all(|a| on(a, z)), "radar on Z");
        for state in ["foot", "car"] {
            let chain = c.chain(state, false);
            for k in ["N", "Z", "Up", "Down"] {
                let presses = c.lookup(&chain, key_code(k).unwrap()).is_some_and(|t| t.iter().any(|t| matches!(t.what, What::Key(_))));
                assert!(!presses, "{state}: {k} presses no other key");
            }
        }
        // Flying: pitch / roll on the numpad only; the arrows keep their D-pad jobs.
        for state in ["heli", "plane"] {
            let chain = c.chain(state, false);
            for k in ["Up", "Down", "Left", "Right"] {
                assert!(c.lookup(&chain, key_code(k).unwrap()).is_none(), "{state}: {k} doesn't fly");
            }
            assert!(c.lookup(&chain, key_code("Num8").unwrap()).is_some(), "{state}: Num8 pitches");
        }
    }

    #[test]
    fn g_and_h_answer_with_or_without_aiming() {
        // The safe's "retry?" prompt asks for the lock-on replies while nobody is aiming.
        let (c, _) = Config::parse(include_str!("../../../config/truekeys.ini"));
        for (key, action) in [("G", "INTERACT_LOCKON_POS"), ("H", "INTERACT_LOCKON_NEG")] {
            for aiming in [false, true] {
                let t = c.lookup(&c.chain("foot", aiming), key_code(key).unwrap()).expect("bound on foot");
                assert!(t.iter().any(|t| matches!(&t.what, What::Action(n, ..) if n == action)), "{key}, aiming: {aiming}");
            }
        }
    }

    #[test]
    fn vehicle_e_talks_and_g_honks() {
        // In vehicles E locks on to a person (natively) and, held, makes the mouse buttons the
        // replies; the horn is on G. One key each: the lock-on is off the Up arrow.
        let (c, _) = Config::parse(include_str!("../../../config/truekeys.ini"));
        let on = |a: &str, k: &str| c.keybind.iter().any(|(n, kk)| n == a && *kk == key_code(k).unwrap());
        assert!(on("INTERACT_LOCKON_VEH", "E") && !on("INTERACT_LOCKON_VEH", "Up"));
        assert!(on("VEH_HORN", "G") && !on("VEH_HORN", "E"));
        let e = key_code("E").unwrap();
        for state in ["car", "boat", "passenger"] {
            let t = c.lookup(&c.chain(state, false), e).expect("E in a vehicle");
            assert!(t.iter().any(|t| matches!(&t.what, What::Layer(n) if n == "talk")), "{state}");
        }
        for state in ["heli", "plane"] {
            assert!(c.lookup(&c.chain(state, false), e).is_none_or(|t| t.is_empty()), "{state}: no talk layer");
        }
        let talk = c.with_layer(c.chain("car", false), "talk");
        for k in ["Mouse1", "Mouse2"] {
            assert!(c.binds_in("talk", key_code(k).unwrap()), "{k} replies");
            assert!(c.lookup(&talk, key_code(k).unwrap()).is_some());
        }
    }

    #[test]
    fn r_also_melees_on_foot() {
        // Doors: left click's ATTACK stops the kick, so R sends the melee actions too (on foot and
        // aiming, which falls through to [foot]); vehicles keep R as it was.
        let (c, _) = Config::parse(include_str!("../../../config/truekeys.ini"));
        let r = key_code("R").unwrap();
        for aim in [false, true] {
            let t = c.lookup(&c.chain("foot", aim), r).expect("R on foot");
            assert!(t.iter().any(|t| matches!(&t.what, What::Action(n, _, _) if n == "MELEE_ATTACK_HOLD_ON")));
        }
        assert!(c.lookup(&c.chain("car", false), r).is_none());
    }

    #[test]
    fn adjusting_the_cue_does_not_turn_the_shot() {
        // [pool_cue] in front: WASD are named there with nothing to send, aiming (A / D) or not.
        let (c, notes) = Config::parse(include_str!("../../../config/truekeys.ini"));
        assert!(notes.is_empty(), "{notes:?}");
        for aiming in [false, true] {
            let chain = c.with_layer(c.chain("foot", aiming), "pool_cue");
            for key in ["W", "A", "S", "D"] {
                assert!(c.lookup(&chain, key_code(key).unwrap()).is_some_and(|t| t.is_empty()), "{key}");
            }
        }
    }

    #[test]
    fn placing_the_cue_ball_does_not_walk() {
        // [pool_ball] in front, aiming or not: WASD send the ball's two axes and nothing else, both
        // of them never 0 (the game moves the ball only then).
        let (c, _) = Config::parse(include_str!("../../../config/truekeys.ini"));
        for aiming in [false, true] {
            let chain = c.with_layer(c.chain("foot", aiming), "pool_ball");
            for key in ["W", "A", "S", "D"] {
                let t = c.lookup(&chain, key_code(key).unwrap()).expect("bound");
                assert_eq!(t.len(), 2, "{key}");
                for ball in ["ID_2FE", "ID_2FF"] {
                    assert!(t.iter().any(|t| matches!(&t.what, What::Action(n, _, v) if n == ball && *v != 0.0)), "{key}: {ball}");
                }
            }
        }
    }

    #[test]
    fn mouse_settings_parse() {
        let text = "# top\n[mouse]\n# how fast\nsensitivity = 1.0\ncamera = look\n\n[foot]\nW = JUMP\n";
        let (c, notes) = Config::parse(text);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(c.mouse.camera, CameraMode::Look);
        assert!(c.lookup(&c.chain("foot", false), 0x57).is_some());
        assert_eq!(Config::parse("[mouse]\ncamera = off\n").0.mouse.camera, CameraMode::Off);
        assert_eq!(Config::parse("[mouse]\ncamera = native\n").0.mouse.camera, CameraMode::Native);
    }

    #[test]
    fn weapon_targets_parse() {
        let (c, notes) = Config::parse("[foot]\n1 = weapon:1\nWheelDown = weapon:next\nWheelUp = weapon:prev\n2 = weapon:0 weapon:x\n");
        assert_eq!(notes.len(), 2, "{notes:?}");
        let foot = c.chain("foot", false);
        assert_eq!(c.lookup(&foot, key_code("1").unwrap()).unwrap()[0].what, What::Weapon(WeaponOp::Slot(1)));
        assert_eq!(c.lookup(&foot, WHEEL_DOWN).unwrap()[0].what, What::Weapon(WeaponOp::Next));
        assert_eq!(c.lookup(&foot, WHEEL_UP).unwrap()[0].what, What::Weapon(WeaponOp::Prev));
    }

    #[test]
    fn new_mouse_settings_parse() {
        let (c, notes) = Config::parse("[mouse]\nvertical_sensitivity = 0.8\nno_coast = on\nmenu_hover = off\nmenu_click_on_item = false\nmenu_pointer_speed = 2\nphone_navigation_sensitivity = 0.33\n");
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(c.mouse.vertical_sensitivity, 0.8);
        assert!(c.mouse.no_coast && !c.mouse.menu_hover && !c.mouse.menu_click_on_item);
        assert_eq!(c.mouse.menu_pointer_speed, 2.0);
        assert_eq!(c.mouse.phone_navigation_sensitivity, 0.33);
    }

    #[test]
    fn key_names_round_trip() {
        for n in ["W", "7", "F10", "Mouse2", "WheelUp", "LShift", "Num8", "Period"] {
            assert_eq!(key_name(key_code(n).unwrap()), n);
        }
    }
}
