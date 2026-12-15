//! Which keycap each Xbox button icon becomes, per player state.
//!
//! The game draws a prompt's buttons as `platform_xbsx.input_icons.Main_Button_<N>` from
//! input_icons.gfx (N: see [`BUTTONS`], found by rendering the game's library). Our library
//! (tools/make_icon_library.py) adds keycap N = 1000 + i for keycap i of glyphs.bin. For each
//! button and state this picks the key the player presses for it, the way truekeys.ini binds
//! keys: a key pressing that pad input (`pad:A`), else the key bound to what the button mostly does
//! in that state ([`primary`]). Pure; tested on the host.

use alloc::vec::Vec;

use crate::config::{Config, Pad, What};

pub const KEYCAP_BASE: u32 = 1000;

pub fn picker_accept_keycap(keycaps: &[u16], icon: u32) -> Option<u32> {
    let key = icon.checked_sub(KEYCAP_BASE).and_then(|index| keycaps.get(index as usize));
    // The builder may supply the raw controller A icon or an already resolved keycap.
    if icon == 30 || key == Some(&0x0D) {
        space_keycap(keycaps)
    } else {
        None
    }
}

pub fn space_keycap(keycaps: &[u16]) -> Option<u32> {
    keycaps.iter().position(|&code| code == 0x20).map(|i| KEYCAP_BASE + i as u32)
}

/// (icon number, pad input, name).
pub const BUTTONS: &[(u32, Pad, &str)] = &[
    (30, Pad::Button(0x6), "A"),
    (31, Pad::Button(0x5), "B"),
    (32, Pad::Button(0x7), "X"),
    (33, Pad::Button(0x4), "Y"),
    (34, Pad::Button(0x2), "LB"),
    (36, Pad::Button(0x3), "RB"),
    (35, Pad::LeftTrigger, "LT"),
    (37, Pad::RightTrigger, "RT"),
    (38, Pad::Button(0xB), "MENU"),
    (39, Pad::Button(0x8), "VIEW"),
    (16, Pad::Button(0x9), "LS"),
    (25, Pad::Button(0xA), "RS"),
    (4, Pad::Button(0xC), "UP"),
    (5, Pad::Button(0xE), "DOWN"),
    (6, Pad::Button(0xF), "LEFT"),
    (7, Pad::Button(0xD), "RIGHT"),
    (12, Pad::LeftStick(0.0, -1.0), "LS_UP"),
    (13, Pad::LeftStick(0.0, 1.0), "LS_DOWN"),
    (14, Pad::LeftStick(-1.0, 0.0), "LS_LEFT"),
    (15, Pad::LeftStick(1.0, 0.0), "LS_RIGHT"),
];

/// These actions share the menu's native Enter key, independently of the host pad preset.
pub fn is_menu_accept(action: &str) -> bool {
    matches!(action, "FRONTEND_ACCEPT" | "FRONTEND_RDOWN" | "GAME_MENU_ACCEPT" | "MAP_MENU_ACCEPT")
}

pub fn menu_space_alias(cfg: &Config) -> bool {
    cfg.lookup(&cfg.chain("menu", false), 0x20)
        .is_some_and(|targets| targets.iter().any(|t| matches!(t.what, What::Key(0x0D))))
}

/// What a button mostly does in `state` (the actions to look for, in order).
pub fn primary(state: &str, button: &str) -> &'static [&'static str] {
    let family = match state {
        "foot" | "menu" | "heli" | "plane" | "bicycle" => state,
        _ => "vehicle",
    };
    match (family, button) {
        ("foot", "A") => &["JUMP"],
        ("foot", "B") => &["DUCK", "CONTEXT_B"],
        ("foot", "X") => &["RELOAD", "MELEE_ATTACK"],
        ("foot", "Y") => &["ENTER", "CONTEXT_Y"],
        ("foot", "LB") => &["OPEN_WHEEL_MENU"],
        ("foot", "RB") => &["COVER"],
        ("foot", "LT") => &["AIM"],
        ("foot", "RT") => &["ATTACK"],
        ("foot", "LS") => &["SPRINT"],
        ("foot", "RS") => &["LOOK_BEHIND"],
        ("foot", "DOWN") => &["SELECT_RADAR_MODE"],
        ("foot", "LS_UP") => &["MOVE_UP_ONLY"],
        ("foot", "LS_DOWN") => &["MOVE_DOWN_ONLY"],
        ("foot", "LS_LEFT") => &["MOVE_LEFT_ONLY"],
        ("foot", "LS_RIGHT") => &["MOVE_RIGHT_ONLY"],
        ("menu", "A") => &["FRONTEND_ACCEPT"],
        ("menu", "B") => &["FRONTEND_CANCEL"],
        ("menu", "X") => &["FRONTEND_X"],
        ("menu", "Y") => &["FRONTEND_Y"],
        ("menu", "LB") => &["FRONTEND_LB"],
        ("menu", "RB") => &["FRONTEND_RB"],
        ("menu", "LT") => &["FRONTEND_LT"],
        ("menu", "RT") => &["FRONTEND_RT"],
        ("menu", "LS") => &["FRONTEND_LS"],
        ("menu", "RS") => &["FRONTEND_RS"],
        ("menu", "LS_UP") => &["FRONTEND_NAV_UP"],
        ("menu", "LS_DOWN") => &["FRONTEND_NAV_DOWN"],
        ("menu", "LS_LEFT") => &["FRONTEND_NAV_LEFT"],
        ("menu", "LS_RIGHT") => &["FRONTEND_NAV_RIGHT"],
        ("vehicle", "A") => &["VEH_HANDBRAKE"],
        ("vehicle", "B") => &["VEH_DUCK", "VEH_CAR_BOOST"],
        ("vehicle", "X") => &["VEHICLE_MELEE"],
        ("vehicle", "Y") => &["VEH_EXIT"],
        ("vehicle", "RB") => &["VEH_ATTACK", "VEH_CAR_ATTACK"],
        ("vehicle", "LT") => &["VEH_BRAKE", "VEH_CAR_BRAKE"],
        ("vehicle", "RT") => &["VEH_ACCELERATE", "VEH_CAR_ACCELERATE"],
        ("vehicle", "LS") => &["VEH_HORN"],
        ("vehicle", "RS") => &["LOOK_BEHIND"],
        ("vehicle", "LS_UP") => &["VEH_MOVE_UP_ONLY"],
        ("vehicle", "LS_DOWN") => &["VEH_MOVE_DOWN_ONLY"],
        ("vehicle", "LS_LEFT") => &["VEH_MOVE_LEFT_ONLY", "VEH_CAR_TURN_LEFT_ONLY"],
        ("vehicle", "LS_RIGHT") => &["VEH_MOVE_RIGHT_ONLY", "VEH_CAR_TURN_RIGHT_ONLY"],
        ("bicycle", "A") => &["VEH_PUSHBIKE_SPRINT"],
        ("bicycle", "B") => &["VEH_PUSHBIKE_JUMP"],
        ("bicycle", "Y") => &["VEH_EXIT"],
        ("bicycle", "LT") => &["VEH_PUSHBIKE_FRONT_BRAKE", "VEH_PUSHBIKE_REAR_BRAKE"],
        ("bicycle", "RT") => &["VEH_PUSHBIKE_PEDAL"],
        ("bicycle", "LS") => &["VEH_PUSHBIKE_BELL"],
        ("bicycle", "RS") => &["LOOK_BEHIND"],
        ("heli", "X") => &["VEH_FLY_YAW_LEFT"],
        ("heli", "B") => &["VEH_FLY_YAW_RIGHT"],
        ("heli", "Y") => &["VEH_EXIT"],
        ("heli", "LT") => &["VEH_FLY_THROTTLE_DOWN"],
        ("heli", "RT") => &["VEH_FLY_THROTTLE_UP"],
        ("heli", "RB") => &["VEH_FLY_ATTACK"],
        ("plane", "X") => &["VEH_PLANE_YAW_LEFT", "VEH_FLY_YAW_LEFT"],
        ("plane", "B") => &["VEH_PLANE_YAW_RIGHT", "VEH_FLY_YAW_RIGHT"],
        ("plane", "Y") => &["VEH_EXIT"],
        ("plane", "LT") => &["VEH_PLANE_THROTTLE_DOWN", "VEH_FLY_THROTTLE_DOWN"],
        ("plane", "RT") => &["VEH_PLANE_THROTTLE_UP", "VEH_FLY_THROTTLE_UP"],
        ("plane", "RB") => &["VEH_PLANE_ATTACK", "VEH_FLY_ATTACK"],
        (_, "UP") => &["FRONTEND_UP"],
        (_, "DOWN") => &["FRONTEND_DOWN"],
        (_, "LEFT") => &["FRONTEND_LEFT"],
        (_, "RIGHT") => &["FRONTEND_RIGHT"],
        (_, "MENU") => &["FRONTEND_PAUSE"],
        (_, "VIEW") => &["MAP"],
        _ => &[],
    }
}

/// Keys that are poor stand-ins for a button.
fn avoid(code: u16) -> bool {
    matches!(code, 0x04 | crate::config::WHEEL_UP | crate::config::WHEEL_DOWN)
}

/// The deciding binding of every key in `chain`, in file order (first section that names a key).
fn deciding(cfg: &Config, chain: &[usize]) -> Vec<(u16, usize, usize)> {
    let mut out: Vec<(u16, usize, usize)> = Vec::new(); // (key, section, bind index)
    for &si in chain {
        for (bi, (code, _)) in cfg.sections[si].binds.iter().enumerate() {
            if !out.iter().any(|(c, _, _)| c == code) {
                out.push((*code, si, bi));
            }
        }
    }
    out
}

/// The key that stands for `pad` (whose name is `name`) in `state`, if any.
pub fn key_for(cfg: &Config, state: &str, pad: Pad, name: &str) -> Option<u16> {
    let chain = cfg.chain(state, false);
    let keys = deciding(cfg, &chain);
    let pick = |hit: &dyn Fn(&What) -> bool| -> Option<u16> {
        let mut best: Option<(bool, usize, usize, u16)> = None;
        for (order, &(code, si, bi)) in keys.iter().enumerate() {
            let targets = &cfg.sections[si].binds[bi].1;
            if targets.iter().any(|t| hit(&t.what)) {
                let cand = (avoid(code), targets.len(), order, code);
                if best.is_none_or(|b| (cand.0, cand.1, cand.2) < (b.0, b.1, b.2)) {
                    best = Some(cand);
                }
            }
        }
        best.map(|b| b.3)
    };
    if let Some(k) = pick(&|w| matches!(w, What::Pad(p) if *p == pad)) {
        return Some(k);
    }
    primary(state, name).iter().find_map(|action| key_for_action(cfg, state, action))
}

/// Keys no keyboard has (F13-F24): the ini uses them as go-betweens (`F13 = FRONTEND_LB` in
/// [native], `Q = key:F13` in [menu]).
fn spare(code: u16) -> bool {
    (0x7C..=0x87).contains(&code)
}

/// The key the player presses for `action` (no `INPUT_`) in `state`: a key a section binds to it
/// (the state's own sections, then its aim and wheel layers), else the action's [native] key, or
/// the key that presses that one when it is a spare key. None for an axis (a key pushes it the
/// other way too): those keep the stick picture.
pub fn key_for_action(cfg: &Config, state: &str, action: &str) -> Option<u16> {
    let plain = cfg.chain(state, false);
    let hit = |keys: &[(u16, usize, usize)], want: &dyn Fn(&What) -> bool| -> Option<u16> {
        let mut best: Option<(bool, usize, usize, u16)> = None;
        for (order, &(code, si, bi)) in keys.iter().enumerate() {
            let targets = &cfg.sections[si].binds[bi].1;
            if targets.iter().any(|t| want(&t.what)) {
                let cand = (avoid(code), targets.len(), order, code);
                if best.is_none_or(|b| (cand.0, cand.1, cand.2) < (b.0, b.1, b.2)) {
                    best = Some(cand);
                }
            }
        }
        best.map(|b| b.3)
    };
    let chains = [plain.clone(), cfg.chain(state, true), cfg.with_wheel(plain)].map(|chain| deciding(cfg, &chain));
    for keys in &chains {
        if hit(keys, &|w| matches!(w, What::Action(n, _, v) if n == action && *v < 0.0)).is_some() {
            return None;
        }
        if let Some(k) = hit(keys, &|w| matches!(w, What::Action(n, _, v) if n == action && *v > 0.0)) {
            return Some(k);
        }
    }
    let native = cfg.keybind.iter().find(|(n, _)| n == action).map(|&(_, k)| k)?;
    if state == "menu" && native == 0x0D && is_menu_accept(action) && menu_space_alias(cfg) {
        return Some(0x20);
    }
    if !spare(native) {
        return Some(native);
    }
    chains.iter().find_map(|keys| hit(keys, &|w| matches!(w, What::Key(k) if *k == native)))
}

/// The two keys that move a signed axis in the active state, in negative/positive order.
pub fn axis_keys(cfg: &Config, state: &str, action: &str) -> Option<[u16; 2]> {
    let keys = deciding(cfg, &cfg.chain(state, false));
    let find = |direction| {
        keys.iter().find_map(|&(code, si, bi)| {
            cfg.sections[si].binds[bi].1.iter().any(|target| {
                matches!(&target.what, What::Action(name, _, value)
                    if name == action && *value * direction > 0.0)
            }).then_some(code)
        })
    };
    let (left, right) = (find(-1.0)?, find(1.0)?);
    (left != right).then_some([left, right])
}

/// Axes whose prompt names both keys (the stash's left / right, the claw vehicle's "MOVE ARM"
/// up / down: ID_132, next to VEH_ARTICULATED_ARM_*), rather than keeping the stick picture.
pub fn is_paired_axis(action: &str) -> bool {
    matches!(action, "GAME_MENU_LEFT_AXIS_X" | "ID_132")
}

/// The shop's own action labels follow the native keys routed by the controls.
pub fn shop_hint_key(action: &str, tabs: bool, accept: bool) -> Option<u16> {
    match action {
        "FRONTEND_LB" | "GAME_MENU_TAB_LEFT" | "GAME_MENU_TAB_LEFT_ALT" if tabs => Some(0x51),
        "FRONTEND_RB" | "GAME_MENU_TAB_RIGHT" | "GAME_MENU_TAB_RIGHT_ALT" if tabs => Some(0x45),
        "FRONTEND_ACCEPT" | "GAME_MENU_ACCEPT" | "FRONTEND_RDOWN" if accept => Some(0x20),
        _ => None,
    }
}

/// The key a `layer:` section that is on binds to `action` (the first of `layers` that does).
pub fn layer_key_for_action(cfg: &Config, layers: &[&str], action: &str) -> Option<u16> {
    layers.iter().find_map(|name| {
        let i = cfg.sections.iter().position(|s| s.name == *name)?;
        cfg.sections[i]
            .binds
            .iter()
            .find(|(_, ts)| ts.iter().any(|t| matches!(&t.what, What::Action(n, _, v) if n == action && *v > 0.0)))
            .map(|&(c, _)| c)
    })
}

/// For an action in a layer that a held key of a layer that is on opens (`[radio] Mouse2 =
/// layer:radio_tabs`, then `[radio_tabs] WheelDown = ...`): (the held key, the key in that layer).
pub fn nested_layer_key_for_action(cfg: &Config, layers: &[&str], action: &str) -> Option<(u16, u16)> {
    layers.iter().find_map(|name| {
        let i = cfg.sections.iter().position(|s| s.name == *name)?;
        cfg.sections[i].binds.iter().find_map(|(held, ts)| {
            ts.iter().find_map(|t| match &t.what {
                What::Layer(inner) if !t.toggle => layer_key_for_action(cfg, &[inner.as_str()], action).map(|k| (*held, k)),
                _ => None,
            })
        })
    })
}

/// The key that, held in `state`, opens a layer where the wheel steps the throttle level
/// (`W = ... layer:throttle`, `[throttle] WheelUp = level:+0.05`): its prompts show "key + wheel".
pub fn wheel_level_key(cfg: &Config, state: &str) -> Option<u16> {
    let chain = cfg.chain(state, false);
    let keys = deciding(cfg, &chain);
    keys.iter().find_map(|&(code, si, bi)| {
        cfg.sections[si].binds[bi].1.iter().find_map(|t| match &t.what {
            What::Layer(name) if !t.toggle => {
                let layer = cfg.sections.iter().find(|s| &s.name == name)?;
                layer
                    .binds
                    .iter()
                    .any(|(k, ts)| (*k == crate::config::WHEEL_UP || *k == crate::config::WHEEL_DOWN) && ts.iter().any(|t| matches!(t.what, What::Level(_))))
                    .then_some(code)
            }
            _ => None,
        })
    })
}

/// The key for `action` in the first state that has one (vehicles first, then on foot, then the
/// rest): for a prompt whose action the current state doesn't bind.
pub fn key_for_action_anywhere(cfg: &Config, action: &str) -> Option<u16> {
    ["car", "vehicle", "motorbike", "boat", "heli", "plane", "bicycle", "foot", "passenger", "menu"]
        .iter()
        .find_map(|state| key_for_action(cfg, state, action))
}

/// (Xbox icon number, keycap icon number) for every button with a key in `state`.
/// `keycaps` lists the key code of keycap i (glyphs.bin order).
pub fn icon_map(cfg: &Config, state: &str, keycaps: &[u16]) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    for &(n, pad, name) in BUTTONS {
        if let Some(k) = key_for(cfg, state, pad, name) {
            if let Some(i) = keycaps.iter().position(|&c| c == k) {
                out.push((n, KEYCAP_BASE + i as u32));
            }
        }
    }
    out
}

/// One of the two script triggers (the safe drill's gauges, meter.rs).
pub fn is_script_trigger(action: &str) -> bool {
    matches!(action, "SCRIPT_LT" | "SCRIPT_RT")
}

/// The action whose key a pool prompt shows instead of `action`'s. The cue is pulled back with a
/// button (MINIGAME_POOL_SET_POWER) or, on a pad, the left stick down too: ID_300 in the ring,
/// MOVE_DOWN_ONLY in the help line. No key sends that one, so both show the button's key.
pub fn pool_pull_action(action: &str, near_table: bool) -> Option<&'static str> {
    (action == "ID_300" || (near_table && action == "MOVE_DOWN_ONLY")).then_some("MINIGAME_POOL_SET_POWER")
}

/// The two axes of the pool table's "adjust cue" (the mouse: pool.rs in the controls). Placing the
/// ball is the same two, but its prompt asks for INPUTGROUP_MOVE.
pub fn is_pool_cue_axis(action: &str) -> bool {
    matches!(action, "ID_2FE" | "ID_2FF")
}

/// The fishing reel prompt names one or both of its right-stick axes.
pub fn fishing_reel_hint(token: &str) -> bool {
    let is_axis = |name: &str| {
        let name = name.trim().trim_matches('~');
        name.eq_ignore_ascii_case("INPUTHC_0x4fd4e558") // ID_292, horizontal
            || name.eq_ignore_ascii_case("INPUTHC_0x95f2f193") // ID_293, vertical
    };
    let token = token.split('|').next().unwrap_or("");
    match token.split_once(',') {
        Some((first, second)) => is_axis(first) && is_axis(second),
        None => is_axis(token),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn picker_accept_replaces_only_the_confirm_icon() {
        use super::{picker_accept_keycap, KEYCAP_BASE};
        let keys = [0xA2, 0x20, 0x0D];
        assert_eq!(picker_accept_keycap(&keys, 30), Some(KEYCAP_BASE + 1));
        assert_eq!(picker_accept_keycap(&keys, KEYCAP_BASE + 2), Some(KEYCAP_BASE + 1));
        assert_eq!(picker_accept_keycap(&keys, KEYCAP_BASE), None);
        assert_eq!(picker_accept_keycap(&keys, 31), None);
        assert_eq!(picker_accept_keycap(&[0x0D], 30), None);
    }
    use super::*;

    #[test]
    fn stash_axis_keys_follow_effective_bindings() {
        const AXIS: &str = "GAME_MENU_LEFT_AXIS_X";
        let (defaults, notes) = Config::parse(include_str!("../../../config/truekeys.ini"));
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(axis_keys(&defaults, "foot", AXIS), Some([0x41, 0x44]));
        let (custom, _) = Config::parse(
            "[foot]\nJ = GAME_MENU_LEFT_AXIS_X*-1\nL = GAME_MENU_LEFT_AXIS_X\n[menu : -]\nJ = GAME_MENU_LEFT_AXIS_X*-1\n",
        );
        assert_eq!(axis_keys(&custom, "foot", AXIS), Some([0x4A, 0x4C]));
        assert_eq!(axis_keys(&custom, "menu", AXIS), None);
    }

    #[test]
    fn claw_arm_prompt_shows_the_numpad_keys() {
        let (c, _) = Config::parse(include_str!("../../../config/truekeys.ini"));
        assert!(is_paired_axis("ID_132"));
        assert_eq!(axis_keys(&c, "car", "ID_132"), Some([key_code("Num8").unwrap(), key_code("Num5").unwrap()]));
    }

    #[test]
    fn pulling_the_cue_back_shows_the_button() {
        let (c, _) = Config::parse(include_str!("../../../config/truekeys.ini"));
        for (asked, near) in [("ID_300", false), ("ID_300", true), ("MOVE_DOWN_ONLY", true)] {
            let action = pool_pull_action(asked, near).expect("a pool prompt");
            assert_eq!(key_for_action(&c, "foot", action), key_code("Mouse1"), "{asked}");
        }
        assert_eq!(pool_pull_action("MOVE_DOWN_ONLY", false), None);
        assert_eq!(pool_pull_action("MOVE_UP_ONLY", true), None);
        // Nothing sends ID_300: if a key ever does, its prompts should show that key.
        assert_eq!(key_for_action_anywhere(&c, "ID_300"), None);
        assert!(is_pool_cue_axis("ID_2FE") && is_pool_cue_axis("ID_2FF") && !is_pool_cue_axis("ID_300"));
    }

    #[test]
    fn only_fishing_reel_axes_use_the_scroll_hint() {
        assert!(fishing_reel_hint("INPUTHC_0x4fd4e558,INPUTHC_0x95f2f193"));
        assert!(fishing_reel_hint("~INPUTHC_0x95F2F193~, ~INPUTHC_0x4fd4e558~|"));
        assert!(fishing_reel_hint("~INPUTHC_0x95f2f193~"));
        assert!(!fishing_reel_hint("INPUTHC_0x69b10623")); // Left-stick lean
        assert!(!fishing_reel_hint("INPUTHC_0xa1cd103a")); // Hook
        assert!(!fishing_reel_hint("INPUTHC_0x4fd4e558,INPUTHC_0xa1cd103a"));
    }

    use crate::config::key_code;

    #[test]
    fn pause_accept_hints_follow_space_alias_only_in_menu() {
        let (cfg, _) = Config::parse("[native]\nEnter = FRONTEND_ACCEPT MAP_MENU_ACCEPT FEED_MESSAGE_ACCEPT\n[menu : -]\nSpace = key:Enter\n");
        assert_eq!(key_for_action(&cfg, "menu", "FRONTEND_ACCEPT"), Some(0x20));
        assert_eq!(key_for_action(&cfg, "menu", "MAP_MENU_ACCEPT"), Some(0x20));
        assert_eq!(key_for_action(&cfg, "foot", "FRONTEND_ACCEPT"), Some(0x0D));
        assert_eq!(key_for_action(&cfg, "menu", "FEED_MESSAGE_ACCEPT"), Some(0x0D));
        let (cfg, _) = Config::parse("[native]\nEnter = FRONTEND_ACCEPT\n[menu : -]\n");
        assert_eq!(key_for_action(&cfg, "menu", "FRONTEND_ACCEPT"), Some(0x0D));
    }

    #[test]
    fn default_bindings_give_pc_keys_per_state() {
        let (c, _) = Config::parse(include_str!("../../../config/truekeys.ini"));
        let k = |state: &str, name: &str| {
            let &(_, pad, _) = BUTTONS.iter().find(|b| b.2 == name).unwrap();
            key_for(&c, state, pad, name)
        };
        assert_eq!(k("foot", "A"), key_code("Space"));
        assert_eq!(k("foot", "LS_UP"), key_code("W"));
        assert_eq!(k("foot", "RT"), key_code("Mouse1"));
        assert_eq!(k("car", "RT"), key_code("W"));
        assert_eq!(k("car", "Y"), key_code("F"));
        assert_eq!(k("menu", "A"), key_code("Space"));
        assert_eq!(k("menu", "B"), key_code("LCtrl"));
        assert_eq!(k("menu", "X"), key_code("R"));
        assert_eq!(k("menu", "LB"), key_code("Q"));
        assert_eq!(k("menu", "RB"), key_code("E"));
        assert_eq!(k("foot", "LB"), key_code("Tab"));
        assert_eq!(k("foot", "RB"), key_code("Q"));
        let a = |state: &str, action: &str| key_for_action(&c, state, action);
        assert_eq!(a("foot", "GAME_MENU_CANCEL"), key_code("LCtrl"));
        assert_eq!(a("foot", "GAME_MENU_ACCEPT"), key_code("Enter"));
        assert_eq!(a("foot", "HUD_QUICK_SELECT_NEXT_WHEEL"), key_code("Mouse2"));
        assert_eq!(a("foot", "HUD_QUICK_SELECT_QUICK_USE_SECONDARY"), key_code("F"));
        assert_eq!(a("foot", "PHONE"), key_code("N"));
        // Through a spare key, pressed while aiming: the wheel zooms a scope, X switches shoulder.
        assert_eq!(a("foot", "SNIPER_ZOOM_IN_SECONDARY"), key_code("WheelUp"));
        assert_eq!(a("foot", "SNIPER_ZOOM_OUT_SECONDARY"), key_code("WheelDown"));
        assert_eq!(a("foot", "SWITCH_SHOULDER"), key_code("X"));
        assert_eq!(a("foot", "MOVE_UD"), None);
        assert_eq!(a("foot", "NOT_AN_ACTION"), None);
        let caps = [key_code("Space").unwrap(), key_code("W").unwrap()];
        let m = icon_map(&c, "foot", &caps);
        assert!(m.contains(&(30, 1000)) && m.contains(&(12, 1001)));
    }

    #[test]
    fn layer_keys_for_radio_menu() {
        let (c, _) = Config::parse(include_str!("../../../config/truekeys.ini"));
        let on = ["radio"];
        assert_eq!(layer_key_for_action(&c, &on, "HUD_QUICK_SELECT_AUDIO_SELECTION_NEXT"), Some(crate::config::WHEEL_DOWN));
        assert_eq!(nested_layer_key_for_action(&c, &on, "HUD_QUICK_SELECT_RIGHT_AXIS_Y"), Some((0x02, crate::config::WHEEL_DOWN)));
        assert_eq!(nested_layer_key_for_action(&c, &[], "HUD_QUICK_SELECT_RIGHT_AXIS_Y"), None);
    }

    #[test]
    fn a_vehicle_action_has_its_key_from_another_state() {
        let (c, _) = Config::parse(include_str!("../../../config/truekeys.ini"));
        assert_eq!(key_for_action(&c, "foot", "VEH_ACCELERATE"), None);
        assert_eq!(key_for_action_anywhere(&c, "VEH_ACCELERATE"), Some(0x57));
    }

    #[test]
    fn the_throttle_has_no_wheel_by_default() {
        // The level is the pressure meter (pressure_key + mouse) now: rev prompts show plain W.
        let (c, _) = Config::parse(include_str!("../../../config/truekeys.ini"));
        assert_eq!(wheel_level_key(&c, "car"), None);
        // A file that still steps it with the wheel while W is held keeps the "W + wheel" icon.
        let (c, _) = Config::parse("[car]\nW = VEH_ACCELERATE*level layer:throttle\n[throttle : -]\nWheelUp = level:+0.05\nWheelDown = level:-0.05\n");
        assert_eq!(wheel_level_key(&c, "car"), Some(0x57));
        assert_eq!(wheel_level_key(&c, "foot"), None);
    }
    #[test]
    fn shop_hints_only_override_the_active_shop_actions() {
        assert_eq!(shop_hint_key("GAME_MENU_TAB_LEFT", true, false), Some(0x51));
        assert_eq!(shop_hint_key("GAME_MENU_TAB_RIGHT_ALT", true, false), Some(0x45));
        assert_eq!(shop_hint_key("GAME_MENU_ACCEPT", false, true), Some(0x20));
        assert_eq!(shop_hint_key("GAME_MENU_ACCEPT", true, false), None);
        assert_eq!(shop_hint_key("GAME_MENU_TAB_LEFT", false, true), None);
        assert_eq!(shop_hint_key("SHOP_BUY", true, true), None);
    }
}
