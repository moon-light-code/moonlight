//! Rules of the keyboard and mouse taken from the title's input-context
//! data (`keymap_context_actions.tsv`, build 1.0.2.1), not from lists of
//! screen names: per context, its game group (`GameMenu`, `Minigame`,
//! `GameMode`, `MAIN`...) and its OWN actions. A context's children are left
//! out on purpose: through them `OnFoot` holds the menu cancels and the
//! cursor actions, and Esc would never be the pause on foot.
//!
//! - [`esc_route`]: Esc is a screen's "back" when a context on now
//!   owns an action the key table binds to Esc that is not the pause; else
//!   Esc is the pause. The caller gives the contexts on and the table's Esc
//!   actions, so a rebind follows.
//! - [`reads_cursor`]: the context owns `INPUT_CURSOR_X` / `_ACCEPT`.
//! - [`menu_cursor_data`]: a screen where the mouse is let go: it
//!   reads the cursor; or it has no walking action of its own and is in
//!   `GameMenu`, or is a list menu (own up, down, accept and cancel) outside
//!   `MAIN`, `GameMode` and `Minigame`.

use std::collections::HashMap;
use std::sync::LazyLock;

pub use crate::namehash::joaat;

const TSV: &str = include_str!("keymap_context_actions.tsv");

/// One input context of the title.
#[derive(Debug)]
pub struct Context {
    /// The name, empty when the data has only the hash.
    pub name: &'static str,
    /// The game group (`hash_216B8348`), 0 for none.
    pub group: u32,
    /// Its own actions (hashes).
    pub actions: Vec<u32>,
}

static TABLE: LazyLock<HashMap<u32, Context>> = LazyLock::new(|| {
    let mut out = HashMap::new();
    for line in TSV.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let f: Vec<&'static str> = line.split('\t').collect();
        let Some(hash) = f
            .first()
            .and_then(|h| u32::from_str_radix(h.trim(), 16).ok())
        else {
            continue;
        };
        out.insert(
            hash,
            Context {
                name: f.get(1).map_or("", |s| s.trim()),
                group: f
                    .get(2)
                    .and_then(|g| u32::from_str_radix(g.trim(), 16).ok())
                    .unwrap_or(0),
                actions: f
                    .get(4)
                    .map(|v| {
                        v.split(',')
                            .filter_map(|a| u32::from_str_radix(a.trim(), 16).ok())
                            .collect()
                    })
                    .unwrap_or_default(),
            },
        );
    }
    out
});

pub fn context(hash: u32) -> Option<&'static Context> {
    TABLE.get(&hash)
}

/// How many contexts the data has (every context of the title's control
/// data: 508 in build 1.0.2.1).
#[cfg(test)]
fn count() -> usize {
    TABLE.len()
}

const GROUP_GAME_MENU: u32 = joaat("GameMenu");
const GROUP_MAIN: u32 = joaat("MAIN");
const GROUP_GAME_MODE: u32 = joaat("GameMode");
const GROUP_MINIGAME: u32 = joaat("Minigame");
const CURSOR_ACTIONS: [u32; 2] = [joaat("INPUT_CURSOR_X"), joaat("INPUT_CURSOR_ACCEPT")];
const WALKING: [u32; 2] = [joaat("INPUT_MOVE_LR"), joaat("INPUT_MOVE_UD")];
const LIST_GAME_MENU: [u32; 4] = [
    joaat("INPUT_GAME_MENU_UP"),
    joaat("INPUT_GAME_MENU_DOWN"),
    joaat("INPUT_GAME_MENU_ACCEPT"),
    joaat("INPUT_GAME_MENU_CANCEL"),
];
const LIST_FRONTEND: [u32; 4] = [
    joaat("INPUT_FRONTEND_UP"),
    joaat("INPUT_FRONTEND_DOWN"),
    joaat("INPUT_FRONTEND_ACCEPT"),
    joaat("INPUT_FRONTEND_CANCEL"),
];

/// The title reads the mouse pointer in this context (its own
/// `INPUT_CURSOR_X` or `INPUT_CURSOR_ACCEPT`).
pub fn reads_cursor(hash: u32) -> bool {
    context(hash).is_some_and(|c| c.actions.iter().any(|a| CURSOR_ACTIONS.contains(a)))
}

/// Why the mouse is let go in this context (`None`: not a menu).
pub fn menu_cursor_data(hash: u32) -> Option<&'static str> {
    let c = context(hash)?;
    if reads_cursor(hash) {
        return Some("reads the cursor (INPUT_CURSOR_*)");
    }
    if c.actions.iter().any(|a| WALKING.contains(a)) {
        return None;
    }
    if c.group == GROUP_GAME_MENU {
        return Some("game group GameMenu");
    }
    let all = |set: &[u32; 4]| set.iter().all(|a| c.actions.contains(a));
    if (all(&LIST_GAME_MENU) || all(&LIST_FRONTEND))
        && ![GROUP_MAIN, GROUP_GAME_MODE, GROUP_MINIGAME].contains(&c.group)
    {
        return Some("list menu (own up, down, accept and cancel)");
    }
    None
}

/// `keymap_ui_menu_contexts.tsv` (made from the UI's input contexts): the
/// `ActionContext` of each `uiSimpleMenuInputContext` that lets the mouse go
/// (the shops, ATM, task log, laptop...), `menu` = 1. The wheels, cameras,
/// the map and the in-play ones are not listed.
const UI_MENU_TSV: &str = include_str!("keymap_ui_menu_contexts.tsv");

static UI_MENUS: LazyLock<Vec<u32>> = LazyLock::new(|| {
    UI_MENU_TSV
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let hash = u32::from_str_radix(f.first()?.trim(), 16).ok()?;
            (f.get(2).map(|m| m.trim()) == Some("1")).then_some(hash)
        })
        .collect()
});

/// The context is the `ActionContext` of a menu input context of the UI
/// (the UI asks for it, kept, while a screen with that input context has
/// the focus: `ShopMenu` in the four shops and services measured).
pub fn ui_menu_context(hash: u32) -> bool {
    UI_MENUS.contains(&hash)
}

/// Why Esc is a screen's "back" now: the context on and its own action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EscCancel {
    pub context: u32,
    pub action: u32,
}

/// Esc "backs" that count only in some of the contexts that own them: the
/// action is in an in-play context too, where Esc must stay the pause.
/// - `0x514cdf47` closes the post-it (`0xc30bb90f`, opened with `E`); the
///   title binds it to the pad's B only and `OnFoot` owns it as well.
const ESC_BACK_ONLY_IN: [(u32, &[u32]); 1] = [(0x514c_df47, &[0xc30b_b90f])];

/// Whether `action`, an Esc "back" of the table, counts in `ctx`
/// ([`ESC_BACK_ONLY_IN`]; every other one counts everywhere).
fn esc_back_counts_in(ctx: u32, action: u32) -> bool {
    ESC_BACK_ONLY_IN
        .iter()
        .find(|(a, _)| *a == action)
        .is_none_or(|(_, only)| only.contains(&ctx))
}

/// Where Esc goes. `active`: the contexts on now (in the order the reason is
/// looked for); `is_esc_cancel(action)`: the table binds Esc to the action
/// and it is not the pause. `None`: Esc is the pause.
pub fn esc_route(active: &[u32], is_esc_cancel: impl Fn(u32) -> bool) -> Option<EscCancel> {
    active.iter().find_map(|&ctx| {
        let c = context(ctx)?;
        c.actions
            .iter()
            .copied()
            .find(|&a| is_esc_cancel(a) && esc_back_counts_in(ctx, a))
            .map(|action| EscCancel {
                context: ctx,
                action,
            })
    })
}

// ---------------------------------------------------------------------------
// The mouse axes (`keymap_mouse_axes.tsv`).
// ---------------------------------------------------------------------------

/// The right-stick axes of the contexts that switch the camera off (the
/// stick minigames) and the aircraft's pitch and roll, fed by the mouse:
/// `action`, `X|Y`, contexts (hashes), mode (`delta`, `position:<hashes>`,
/// `flight`), tab-separated.
const MOUSE_AXES_TSV: &str = include_str!("keymap_mouse_axes.tsv");

/// The mouse's axis a row takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseAxis {
    X,
    Y,
}

/// How the title reads a row's axis.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AxisMode {
    /// As a motion.
    Delta,
    /// As the stick's POSITION in these contexts (a subset of the row's).
    Position(Vec<u32>),
    /// The aircraft's pitch and roll, from the pilot's seat.
    Flight,
}

/// A row of [`MOUSE_AXES_TSV`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AxisRow {
    pub action: &'static str,
    pub axis: MouseAxis,
    pub contexts: Vec<u32>,
    pub mode: AxisMode,
}

fn hashes(text: &str) -> Vec<u32> {
    text.split(',').filter_map(|h| u32::from_str_radix(h.trim(), 16).ok()).collect()
}

/// One line of the table (`None`: a comment, a blank line or not a row).
fn parse_axis_row(line: &'static str) -> Option<AxisRow> {
    if line.starts_with('#') || line.trim().is_empty() {
        return None;
    }
    let f: Vec<&'static str> = line.split('\t').collect();
    let axis = match f.get(1).map(|s| s.trim()) {
        Some("X") => MouseAxis::X,
        Some("Y") => MouseAxis::Y,
        _ => return None,
    };
    let action = f[0].trim();
    if action.is_empty() {
        return None;
    }
    let contexts = f.get(2).map(|v| hashes(v)).unwrap_or_default();
    let mode = match f.get(3).map(|m| m.trim()) {
        Some("flight") => AxisMode::Flight,
        Some(m) if m.starts_with("position:") => {
            AxisMode::Position(hashes(&m["position:".len()..]).into_iter().filter(|h| contexts.contains(h)).collect())
        }
        _ => AxisMode::Delta,
    };
    Some(AxisRow { action, axis, contexts, mode })
}

/// The rows of the mouse axes' table.
pub fn mouse_axis_rows() -> &'static [AxisRow] {
    static ROWS: LazyLock<Vec<AxisRow>> = LazyLock::new(|| MOUSE_AXES_TSV.lines().filter_map(parse_axis_row).collect());
    &ROWS
}

/// A context whose own right-stick axes take the mouse: a stick minigame
/// (a row that is not the aircraft's).
pub fn is_mouse_axis_context(hash: u32) -> bool {
    mouse_axis_rows().iter().any(|r| r.mode != AxisMode::Flight && r.contexts.contains(&hash))
}

/// The contexts where the title reads a row's axis as the stick's POSITION
/// (there the mouse moves a centred stick, not a motion).
pub fn mouse_axis_position_contexts() -> &'static [u32] {
    static LIST: LazyLock<Vec<u32>> = LazyLock::new(|| {
        let mut out = Vec::new();
        for row in mouse_axis_rows() {
            if let AxisMode::Position(hashes) = &row.mode {
                for &h in hashes {
                    if !out.contains(&h) {
                        out.push(h);
                    }
                }
            }
        }
        out
    });
    &LIST
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The actions the default key table binds to Esc, the two pauses left
    /// out (what the key table gives the rule; its own tests check this list).
    pub(crate) const ESC_CANCEL_ACTIONS: [u32; 13] = [
        joaat("INPUT_MINIGAME_QUIT"),
        joaat("INPUT_QUIT"),
        joaat("INPUT_FRONTEND_CANCEL"),
        joaat("INPUT_FRONTEND_RRIGHT"),
        joaat("INPUT_MAP_MENU_CANCEL"),
        joaat("INPUT_GAME_MENU_CANCEL"),
        joaat("INPUT_CAMERA_BACK"),
        joaat("INPUT_CELLPHONE_CANCEL"),
        joaat("INPUT_FEED_MESSAGE_BACK"),
        joaat("INPUT_FRONTEND_KEYMAPPING_CANCEL"),
        joaat("INPUT_REPLAY_TOGGLE_TIMELINE"),
        0xed3b_b0ff,
        // Closes the post-it (a back only there: `ESC_BACK_ONLY_IN`).
        0x514c_df47,
    ];

    fn esc_actions() -> Vec<u32> {
        ESC_CANCEL_ACTIONS.to_vec()
    }

    fn route(active: &[u32]) -> Option<EscCancel> {
        let esc = esc_actions();
        esc_route(active, |a| esc.contains(&a))
    }

    const ON_FOOT: u32 = joaat("OnFoot");
    /// The social feed menu's context (its name is left out of the data).
    const FEED_MENU: u32 = 0x5da5_a7eb;
    const IN_VEHICLE: u32 = joaat("InVehicle");

    #[test]
    fn the_kept_contexts_and_the_rule_for_the_rest() {
        // Every context of the title's control data.
        assert_eq!(count(), 508);
        let shop = context(joaat("ShopCatalogue")).expect("ShopCatalogue");
        assert_eq!(shop.name, "ShopCatalogue");
        assert_eq!(shop.group, GROUP_GAME_MENU);
        assert!(shop.actions.contains(&joaat("INPUT_GAME_MENU_CANCEL")));
    }

    /// Every named row is the title's hash of its name: the tables hold ids
    /// and names only, and anyone can check them.
    #[test]
    fn every_name_is_its_hash() {
        for (&hash, c) in TABLE.iter().filter(|(_, c)| !c.name.is_empty()) {
            assert_eq!(joaat(c.name), hash, "{}", c.name);
        }
        for f in UI_MENU_TSV.lines().filter(|l| !l.starts_with('#')).map(|l| l.split('\t').collect::<Vec<_>>()) {
            assert_eq!(format!("{:08X}", joaat(f[1])), f[0], "{}", f[1]);
        }
    }

    #[test]
    fn the_hash_is_the_titles() {
        assert_eq!(joaat("GameMenu"), 0x0f1b_373c);
        assert_eq!(joaat("gamemenu"), joaat("GameMenu"));
        assert_eq!(joaat("INPUT_PREV_CAMERA"), 0x098c_0832);
    }

    /// The post-it's close is Esc's back on the post-it, and on foot alone
    /// (which owns the same action) Esc stays the pause.
    #[test]
    fn esc_closes_the_post_it_and_pauses_on_foot() {
        const POST_IT: u32 = 0xc30b_b90f;
        const CLOSE: u32 = 0x514c_df47;
        assert!(context(POST_IT).expect("post-it").actions.contains(&CLOSE));
        assert!(context(ON_FOOT).expect("OnFoot").actions.contains(&CLOSE));
        assert_eq!(route(&[ON_FOOT]), None);
        assert_eq!(
            route(&[ON_FOOT, POST_IT]),
            Some(EscCancel {
                context: POST_IT,
                action: CLOSE
            })
        );
    }

    #[test]
    fn the_pause_is_not_a_back() {
        for pause in ["INPUT_FRONTEND_PAUSE", "INPUT_FRONTEND_PAUSE_ALTERNATE"] {
            assert!(!ESC_CANCEL_ACTIONS.contains(&joaat(pause)), "{pause}");
        }
    }

    /// Measured: the gun shop (ShopCatalogue and NoPlayerControl, both
    /// asked for every frame): Esc is the shop's "Sair".
    #[test]
    fn esc_in_the_shop_is_the_shops_cancel() {
        let r = route(&[ON_FOOT, joaat("NoPlayerControl"), joaat("ShopCatalogue")]);
        assert_eq!(
            r,
            Some(EscCancel {
                context: joaat("ShopCatalogue"),
                action: joaat("INPUT_GAME_MENU_CANCEL")
            })
        );
    }

    /// The menus that worked before keep their back.
    #[test]
    fn esc_in_the_old_menus_is_still_back() {
        let front = route(&[ON_FOOT, joaat("FrontendMenu")]).map(|r| r.action);
        assert!(
            front == Some(joaat("INPUT_FRONTEND_CANCEL"))
                || front == Some(joaat("INPUT_FRONTEND_RRIGHT")),
            "{front:x?}"
        );
        assert_eq!(
            route(&[ON_FOOT, joaat("map")]).map(|r| r.action),
            Some(joaat("INPUT_MAP_MENU_CANCEL"))
        );
        assert_eq!(
            route(&[ON_FOOT, 0xd60d_9673]).map(|r| r.action),
            Some(joaat("INPUT_FEED_MESSAGE_BACK"))
        );
        for menu in [
            "GameMenu", "Wardrobe", "LobbyMenu", "InspectItem", "DocumentMenus",
        ] {
            assert!(route(&[ON_FOOT, joaat(menu)]).is_some(), "{menu}");
        }
        assert!(route(&[ON_FOOT, FEED_MENU]).is_some());
    }

    /// Every set of contexts MEASURED on in play without a screen
    /// (`keymap_contexts.tsv`, the requests of the logs)
    /// keeps Esc for the pause.
    #[test]
    fn esc_in_play_is_the_pause() {
        let sets: [&[u32]; 13] = [
            &[ON_FOOT],
            &[IN_VEHICLE],
            &[joaat("NoPlayerControl")],
            &[ON_FOOT, joaat("InteractionLockOn")],
            &[ON_FOOT, joaat("PrecisionAimContext")],
            &[ON_FOOT, joaat("PrecisionAimContext"), 0x9914_3149],
            &[ON_FOOT, 0x9914_3149],
            &[IN_VEHICLE, 0x3053_af51],
            &[IN_VEHICLE, joaat("InteractionLockOn")],
            &[ON_FOOT, 0xf4fd_c93b],
            &[IN_VEHICLE, 0xd8f9_e406],
            &[ON_FOOT, 0x632d_f0af, 0xc13c_308e, 0x44b3_5e8f, 0x7b73_cede],
            &[0xa1d3_a97d, ON_FOOT, joaat("PARACHUTE")],
        ];
        for set in sets {
            assert_eq!(route(set), None, "{set:08x?}");
        }
    }

    /// What changes on purpose: a context of play that has
    /// the pad's B as "cancel" of its own takes Esc too, as PC layouts usually do.
    #[test]
    fn esc_cancels_the_multi_input_interaction() {
        assert_eq!(
            route(&[ON_FOOT, joaat("InteractionMultiInputRightTrigger")]).map(|r| r.action),
            Some(joaat("INPUT_GAME_MENU_CANCEL"))
        );
    }

    #[test]
    fn cursor_contexts_are_fourteen() {
        let n = TABLE.keys().filter(|&&h| reads_cursor(h)).count();
        assert_eq!(n, 14);
    }

    #[test]
    fn menu_cursor_by_data() {
        for menu in [
            "ShopCatalogue", "Wardrobe", "GameMenu", "LobbyMenu", "FrontendMenu",
            "map", "GameMenuMouse",
        ] {
            assert!(menu_cursor_data(joaat(menu)).is_some(), "{menu}");
        }
        for play in [
            "OnFoot", "InVehicle", "NoPlayerControl", "AnimalControlSet", "InteractionLockOn",
            "PrecisionAimContext", "PARACHUTE",
        ] {
            assert!(menu_cursor_data(joaat(play)).is_none(), "{play}");
        }
        assert!(menu_cursor_data(FEED_MENU).is_some());
        // The debug context that has every action walks: not a menu.
        assert!(menu_cursor_data(0x9207_1450).is_none());
    }

    /// The UI's menu input contexts are the twelve measured in the shops and
    /// services; the wheels, cameras, map and the in-play ones stay out.
    #[test]
    fn ui_menu_contexts_from_the_data() {
        let names = [
            "ShopMenu", "GenericMenu", "StorageManagementMenu", "TaskLogMenu", "ATM_UI",
            "LaptopUI", "SocialMenu", "ReadOverlayMenu", "ShootingRangeMenu", "ArcadeGameMenuUi",
            "StatusFeedMessage", "FrontendMenu",
        ];
        assert_eq!(UI_MENUS.len(), names.len());
        for n in names {
            assert!(ui_menu_context(joaat(n)), "{n}");
        }
        assert!(ui_menu_context(0xed4a_bc4c));
        for out in [
            "HudQuickSelectMenu", "HudQuickSelectMenuAudio", "CellPhoneCamera",
            "CellPhoneCameraThirdPerson", "PhotoMode", "Map", "GeneralFeedMessage", "OnFoot",
            "NoPlayerControl",
        ] {
            assert!(!ui_menu_context(joaat(out)), "{out}");
        }
    }

    /// The mouse axes' rows name only contexts of this table (the rules
    /// read the same contexts).
    #[test]
    fn mouse_axes_name_known_contexts() {
        let unknown: Vec<String> = mouse_axis_rows()
            .iter()
            .flat_map(|r| r.contexts.iter().map(move |&h| (r.action, h)))
            .filter(|&(_, h)| context(h).is_none())
            .map(|(a, h)| format!("{a} {h:08X}"))
            .collect();
        assert!(unknown.is_empty(), "{unknown:?}");
    }

    /// Every line of the mouse axes' table is a row and its mode parses.
    #[test]
    fn the_mouse_axes_rows_parse() {
        let rows = mouse_axis_rows();
        let lines = MOUSE_AXES_TSV.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).count();
        assert_eq!(rows.len(), lines);
        assert_eq!(rows.iter().filter(|r| r.mode == AxisMode::Flight).count(), 4);
        assert_eq!(rows.iter().filter(|r| r.mode == AxisMode::Delta).count(), 4);
        assert_eq!(mouse_axis_position_contexts(), &[0xd8f9_e406, 0xf4fd_c93b]);
        assert!(is_mouse_axis_context(0x243f_5354));
        // The aircraft's context is not a stick minigame's.
        assert!(!is_mouse_axis_context(0x5b9a_e1ea));
    }
}
