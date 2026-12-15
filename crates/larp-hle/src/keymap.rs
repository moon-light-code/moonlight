//! The keyboard (and mouse buttons) by ACTION in the title's own input
//! mapper, as on the default PC layout
//! (build 1.0.2.1). Off by default: `LARP_NATIVE_KEYMAP=1`, with the engine's
//! keyboard+mouse device attached to the mapper (`LARP_NATIVE_KBM=1`,
//! `crate::nativekbm`).
//!
//! - The default table is data: `keymap_default.tsv` (made from the title's control data and the
//!   default PC QWERTY layout (common PC conventions for third-person action games)): per binding a group (the context it shows under),
//!   an id (`INPUT_JUMP`; `INPUT_MOVE_UD:UP` = the key pushes the stick up;
//!   `0x1234ABCD` = an action of the title without a name), two keys
//!   (`KEY_*`/`MOUSE_*`, the engine's names), where it came from (`title` our
//!   choice, `pcref`, `stick`, `role` = the key of the named actions on the
//!   same pad button in the same group, `-` none), the pad source and the
//!   contexts the action is on in.
//! - The user's file (`keymappings.xml`, `LARP_KEYMAP_FILE`) holds only the
//!   bindings that differ, in the default PC layout's `KeyMappings` layout (`<CustomMappings>
//!   <Actions><Item key="INPUT_SPRINT"><Item><Item>KEY_RSHIFT</Item></Item>
//!   <Item /></Item></Actions></CustomMappings>`: per action, two slots).
//! - Each binding slot is a named source of ours (`larp_kn_<id>_<slot>` ->
//!   `{key, INVALID_SOURCE}`) compiled as a source (`larp_ks_<id>_<slot>`),
//!   and a mapping `{action, sequence, source}` in our set `larp_keys`, put
//!   in after each compile of the title's control data by
//!   `crate::menumappings` (the mechanism of the `INPUT_CURSOR_*`). The
//!   sequence is the one(s) the title's own pad mapping of the action uses
//!   (hold, double press...). A stick direction gets the flags that make the
//!   key give what the stick gives that way with the pad mapping active now
//!   (the title's invert/southpaw sets; the engine's sticks are +1 right and
//!   down: `FRONTEND_NAV_DOWN` is the positive half of `PAD_LY`).
//! - The context is not written anywhere: the engine only lets an action be
//!   on where its context allows it (`E` can be `INPUT_INTERACT_LOCKON_ROB`
//!   locked on a person and the horn in a car). One exception, asked by the
//!   user: Esc. In menus it goes back one screen (`INPUT_FRONTEND_CANCEL`,
//!   `INPUT_GAME_MENU_CANCEL`), in the game it opens the pause
//!   (`INPUT_FRONTEND_PAUSE`, which the pause menu also takes as "close
//!   all"). So the pause bindings of `KEY_ESCAPE` get the unused key 0xE8,
//!   and `crate::nativekbm` sends Esc as 0xE8 while no menu context (with the
//!   cursor actions, `crate::contextprobe`) is on.
//! - A slot without a key (or a mouse key without the device's mouse,
//!   `LARP_NATIVE_KBM_MOUSE=1`) gets no mapping (a binding on
//!   `INVALID_SOURCE` is never updated and kept a stale "live" state); a
//!   rebind needs no layout switch, only a compile (`apply`).
//!
//! N5: once the keys reach the title's mapper (the device attached, our
//! mappings in), the virtual pad stops pressing anything for the keyboard
//! (`gameinput::mouse::mnk_pad`); it stays for the player's identity and the
//! physical pad. `LARP_LEGACY_PAD_KEYS=1` keeps the old binds (emergency).
//!
//! Routes by context (as on the classic PC layout, Q is the radio only in
//! a vehicle; on foot Q is only cover): a binding may carry a route (column
//! 15 (route): context hashes, any on, or `!` none on). Each (key, route) gets
//! an alias, a virtual key of [`ALIAS_CODES`] (Windows assigns none of
//! them, no keyboard sends one, the title's key table names none), as the
//! pause's Esc is 0xE8: the routed slot is mapped on the alias, an unrouted
//! slot of that key on the key AND on every alias of it. At the key's press
//! `crate::nativekbm` sends the alias of the first route that holds with the
//! contexts on now ([`route_param`]), else the key, and the release goes
//! where the press went ([`RouteMemory`]). The remapping screen and the
//! prompts still show the key (`larp_game::prompts::set_key_alias`).
//! `=hashes` makes the alias EXCLUSIVE (as a prompt route's): the unrouted
//! slots of the key stay off it, so while the route holds the key does that
//! action alone (the claw machine's up arrow raises the arm, not also the
//! vehicle interaction that is on beside it).
//!
//! Routes by prompt ("F starts the door's lockpick, F enters the
//! car"): column 16 (route by prompt) = `KEY:MARKER` gives the binding's slot of
//! that key an EXCLUSIVE alias (only this action is on it). At the key's
//! press, when exactly one action with such a route has a prompt on screen
//! whose text has its marker (built by the title in the last
//! [`PROMPT_WINDOW_US`], `crate::promptroute` notes it, [`note_prompt`]),
//! the key goes as that action's alias; with none or two, the key goes as
//! itself (the table's own action: entering the vehicle) or by its context
//! route. Declared rule by rule in the table.
//!
//! Routes by the player's state ("armed, the right button always
//! aims in the car; unarmed, it interacts"): column 15 (route) =
//! `[KEY:][!]state:NAME[;contexts]` ([`StateRoute`]; `armed` = the weapon
//! chosen for the main hand, `crate::playerstate`, read at each mapper
//! update while such a route exists). Only the named key of the binding is
//! routed; its alias is EXCLUSIVE (as a prompt route's). At the press the
//! first state route that holds (state and contexts) wins over the prompt
//! and context routes. Declared in the table.
//!
//! Public API for the remapping screen (K4): [`bindings`], [`bindable_keys`],
//! [`set_key`], [`reset`], [`reset_all`], [`conflicts`], [`save`], [`apply`].

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex};

use crate::namehash::joaat;
use crate::inputnames;

const DEFAULT_TSV: &str = include_str!("keymap_default.tsv");

pub(crate) const KEY_ESCAPE: u32 = 0x1b;
/// The key Esc is sent as outside the menus (VK 0xE8 is unassigned).
pub(crate) const KEY_ESC_GAME: u32 = 0xe8;
const INVALID_SOURCE: u32 = 0xf000;
const SEQ_DIRECT: u32 = 0x96d0_4da8;
const MOUSE_FIRST: u32 = 0x1000;
const MOUSE_END: u32 = 0x100a;
/// The mouse's buttons (left, right, middle, 4, 5): they can be routed (the
/// right button is "interact" with `INTERACT_LOCKON_VEH`'s prompt on screen).
const MOUSE_BUTTONS_END: u32 = 0x1005;
/// The pause actions: Esc there is "only outside the menus".
const PAUSE_ACTIONS: [u32; 2] = [joaat("INPUT_FRONTEND_PAUSE"), joaat("INPUT_FRONTEND_PAUSE_ALTERNATE")];
/// The aliases of the routes, in the order given: virtual keys Windows
/// assigns to no key (0x97..=0x9F "Unassigned", the first nine as before;
/// 0x3A..=0x40 "Undefined"; 0x0E..=0x0F "Unassigned": no keyboard or
/// driver sends them; the title's key table, `crate::inputnames`, names
/// none of them; test `aliases_are_no_real_key`). The list is
/// `larp_game::prompts`' (the icon of each alias shows its key).
pub(crate) const ALIAS_CODES: [u32; 18] =
    [0x97, 0x98, 0x99, 0x9A, 0x9B, 0x9C, 0x9D, 0x9E, 0x9F, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x0E, 0x0F];

/// `param` is one of the aliases.
pub(crate) fn is_alias(param: u32) -> bool {
    ALIAS_CODES.contains(&param)
}

/// Which way a binding moves its action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    /// A button (the key's value, 0 or 1).
    Button,
    Up,
    Down,
    Left,
    Right,
}

impl Dir {
    /// The stick's value that way: the engine's sticks are +1 right and down.
    fn stick_value(self) -> i32 {
        match self {
            Dir::Right | Dir::Down => 1,
            Dir::Left | Dir::Up => -1,
            Dir::Button => 1,
        }
    }
}

/// Where a binding's keys are live (column 15 (route)): with any of these
/// contexts of the title on, or (`not`) with none of them on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    pub not: bool,
    pub contexts: Vec<u32>,
    /// A route by prompt: the action whose prompt on screen picks the alias
    /// (the contexts are then empty and unused).
    pub prompt: Option<u32>,
    /// A route by the player's state (`crate::playerstate`): its contexts,
    /// when there are any, must hold too.
    pub state: Option<StateRoute>,
    /// `=hashes`: a context route whose alias is this binding's alone (an
    /// unrouted binding of the key is not on it).
    pub exclusive: bool,
}

/// The state part of a route (column 15 `[KEY:][!]state:NAME[;contexts]`,
/// "armed, the right button aims in the car; unarmed, it interacts").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StateRoute {
    /// The name in the table (`armed`).
    pub name: &'static str,
    /// Its bit of `crate::playerstate::bits`.
    pub bit: u32,
    /// `!state:...`: the bit off.
    pub not: bool,
    /// `KEY:state:...`: only that key of the binding is routed (the
    /// binding's other key stays everywhere: the d-pad's up arrow
    /// interacts armed or not).
    pub key: Option<u32>,
}

/// The states a route can name, and their bits.
const STATE_NAMES: [(&str, u32); 1] = [("armed", crate::input_state::ARMED)];

impl Route {
    /// `579FFAC8`, `!579FFAC8`, `A,B` (hashes in hex), each exclusive with a
    /// leading `=`; a state route (see [`StateRoute`], exclusive already);
    /// `None` for empty or malformed.
    fn parse(text: &str) -> Option<Route> {
        let t = text.trim();
        let (exclusive, t) = match t.strip_prefix('=') {
            Some(rest) => (true, rest.trim()),
            None => (false, t),
        };
        if t.contains("state:") {
            return if exclusive { None } else { Route::parse_state(t) };
        }
        let (not, contexts) = parse_contexts(t);
        (!contexts.is_empty()).then_some(Route { not, contexts, prompt: None, state: None, exclusive })
    }

    /// `[KEY:][!]state:NAME[;[!]HASH,HASH]`.
    fn parse_state(t: &str) -> Option<Route> {
        let at = t.find("state:")?;
        let (head, tail) = t.split_at(at);
        let (head, not) = match head.strip_suffix('!') {
            Some(h) => (h, true),
            None => (head, false),
        };
        let key = match head {
            "" => None,
            h => Some(parse_key(h.strip_suffix(':')?)?),
        };
        let rest = &tail["state:".len()..];
        let (name, contexts) = match rest.split_once(';') {
            Some((n, c)) => (n, Some(parse_contexts(c))),
            None => (rest, None),
        };
        let &(name, bit) = STATE_NAMES.iter().find(|(n, _)| *n == name.trim())?;
        let (ctx_not, contexts) = match contexts {
            Some((_, list)) if list.is_empty() => return None,
            Some(c) => c,
            None => (false, Vec::new()),
        };
        Some(Route { not: ctx_not, contexts, prompt: None, state: Some(StateRoute { name, bit, not, key }), exclusive: false })
    }

    /// Whether the route holds with these contexts on (none known: none on,
    /// so a `!` route holds and a plain one does not).
    pub(crate) fn holds(&self, on: &[u32]) -> bool {
        self.contexts.iter().any(|c| on.contains(c)) != self.not
    }

    /// A state route holds with these contexts on and the player's state
    /// `bits` (its contexts, if any, and its bit on or, `!`, off).
    pub(crate) fn holds_state(&self, on: &[u32], bits: u32) -> bool {
        let Some(s) = self.state else {
            return false;
        };
        (self.contexts.is_empty() || self.holds(on)) && ((bits & s.bit != 0) != s.not)
    }

    /// The route is for `key` (a state route may name one key of the binding).
    pub(crate) fn applies_to(&self, key: u32) -> bool {
        self.state.and_then(|s| s.key).is_none_or(|k| k == key)
    }

    pub(crate) fn text(&self) -> String {
        if let Some(action) = self.prompt {
            return format!("prompt:{action:08X}");
        }
        let list = self.contexts.iter().map(|c| format!("{c:08X}")).collect::<Vec<_>>().join(",");
        let list = if self.not { format!("!{list}") } else { list };
        let Some(s) = self.state else {
            return if self.exclusive { format!("={list}") } else { list };
        };
        let key = s.key.map_or_else(String::new, |k| format!("{}:", key_name(k)));
        let not = if s.not { "!" } else { "" };
        let ctx = if self.contexts.is_empty() { String::new() } else { format!(";{list}") };
        format!("{key}{not}state:{}{ctx}", s.name)
    }
}

/// `579FFAC8`, `!579FFAC8`, `A,B`: (`!`, the hashes).
fn parse_contexts(text: &str) -> (bool, Vec<u32>) {
    let t = text.trim();
    let (not, rest) = match t.strip_prefix('!') {
        Some(r) => (true, r),
        None => (false, t),
    };
    (not, rest.split(',').filter_map(|h| u32::from_str_radix(h.trim(), 16).ok()).collect())
}

/// One binding: an action (or a direction of an axis action) and two keys.
#[derive(Clone, Debug)]
pub struct Binding {
    /// The group it shows under (the context: `OnFoot`, `FrontendMenu`...).
    pub group: String,
    /// `INPUT_JUMP`, `INPUT_MOVE_UD:UP`, `0x1234ABCD`.
    pub id: String,
    /// `INPUT_JUMP` or `0x1234ABCD` (no name).
    pub action: String,
    /// The joaat of the lower-case name: what the control data holds.
    pub action_hash: u32,
    pub dir: Dir,
    /// The stick (`PAD_LX`...) of a direction, 0 for a button.
    pub axis: u32,
    /// Its flags in the default table (used while the title's are not known).
    pub default_flags: u8,
    /// The pad source in the title's data (`PAD_RDOWN`, `PAD_LY/2`).
    pub pad: String,
    /// Where the action is on (the groups of the table).
    pub contexts: Vec<String>,
    /// `title`, `classic`, `pcref`, `stick`, `role`, `-`.
    pub origin: String,
    pub note: String,
    /// The key follows the default PC layout (two such bindings on one key is what the default PC layout does):
    /// every key of the binding is the default PC layout's.
    pub pcref_like: bool,
    /// Where each key (slot order) comes from (column 9):
    /// `r` the default PC layout gives the action this key, `g` the classic PC layout's list does, `b`
    /// both, `0` another source. Two bindings share a key without a conflict
    /// only when it comes from the same layout in both (measured: the classic
    /// layout's F to enter and the default PC layout's F of the melee attack punched the car).
    pub key_from: [u8; 2],
    /// The title's contexts that have the action as their own (hash): two
    /// bindings are on together only if they share one.
    pub own_contexts: Vec<u32>,
    /// The pad sources of the action in the reference sets (hash of the
    /// mapping's source): "same pad button" only between bindings that
    /// share one of them.
    pub sources: Vec<u32>,
    /// The pad's digital buttons of all the action's sources, no axes
    /// (`botoes`, 14th column, optional): two bindings sharing one are the
    /// same pad button (the LB fires `TAB_LEFT` and `TAB_LEFT_ALT`).
    pub buttons: Vec<String>,
    /// The route of the binding's keys (column 15 (route)); `None`: everywhere.
    pub route: Option<Route>,
    /// The route by prompt (column 16 (route by prompt), `KEY:MARKER`): that key's
    /// slot goes only by the action's prompt on screen with the marker.
    pub prompt_route: Option<(u32, String)>,
    /// The text the title drew with the action in a prompt (12th column): the display name of an action
    /// without an `INPUT_*` name; empty if none.
    pub prompt_name: String,
    /// The display label of an action without a name and without a prompt text
    /// (13th column).
    /// Display order: `prompt_name`, the `INPUT_*` name, then this.
    pub label: String,
    /// The table's keys and the keys in use (after the user's file).
    pub defaults: [Option<u32>; 2],
    pub keys: [Option<u32>; 2],
}

impl Binding {
    pub(crate) fn differs(&self) -> bool {
        self.keys != self.defaults
    }
}

/// A key on two bindings that are on together.
#[derive(Clone, Debug)]
pub struct Conflict {
    pub key: String,
    pub first: String,
    pub second: String,
    pub group: String,
}

struct Table {
    bindings: Vec<Binding>,
    by_id: HashMap<String, usize>,
    /// The bindings whose mappings went into the resolver (only grows).
    mapped: Vec<bool>,
    path: Option<PathBuf>,
}

/// `LARP_NATIVE_KEYMAP=1` with `LARP_NATIVE_KBM=1` (the keys reach the
/// mapper by the engine's keyboard device; `crate::input_gates` warns).
static ON: LazyLock<bool> = LazyLock::new(|| crate::input_gates::gates().keymap);
static LEGACY: LazyLock<bool> =
    LazyLock::new(|| larp_core::switch::on("LARP_LEGACY_PAD_KEYS"));
static TABLE: LazyLock<Mutex<Table>> = LazyLock::new(|| Mutex::new(load()));
/// Our mappings went into a resolver at least once.
static INJECTED: AtomicBool = AtomicBool::new(false);
/// A compile is asked for (`apply`), done at the start of the mapper's update
/// (`crate::nativekbm`'s tick, before the title's update: ).
static RECOMPILE: AtomicBool = AtomicBool::new(false);
/// The keys of each binding as they last went into the mapper ([`plan`]), by id.
static IN_MAPPER: LazyLock<Mutex<HashMap<String, [Option<u32>; 2]>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
/// Bindings whose keys differ from [`IN_MAPPER`] when `apply` was last asked.
static QUEUED_CHANGES: AtomicU32 = AtomicU32::new(0);
static PAD_KEYS_OFF_LOGGED: AtomicBool = AtomicBool::new(false);

/// `LARP_NATIVE_KEYMAP=1` (with `LARP_NATIVE_KBM=1`).
pub fn requested() -> bool {
    *ON
}

/// `LARP_LEGACY_PAD_KEYS=1`: the virtual pad keeps its keyboard binds.
pub fn legacy_pad_keys() -> bool {
    *LEGACY
}

/// The keys go to the title's mapper by action now (device attached, our
/// mappings in).
pub(crate) fn live() -> bool {
    *ON && INJECTED.load(Ordering::Relaxed) && crate::input_state::keyboard_attached()
}

/// N5: the virtual pad presses nothing for the keyboard (logged once when
/// it starts).
pub(crate) fn pad_keys_off() -> bool {
    let off = crate::input_gates::pad_keys_off(
        *ON,
        INJECTED.load(Ordering::Relaxed),
        crate::input_state::keyboard_attached(),
        *LEGACY,
    );
    if off && !PAD_KEYS_OFF_LOGGED.swap(true, Ordering::Relaxed) {
        tracing::info!(
            frame = larp_gpu::frame::current(),
            mouse_buttons_native = crate::input_state::delivers_mouse(),
            "keymap: the virtual pad's keyboard binds are off from now on: every key reaches the title's mapper by action only (LARP_LEGACY_PAD_KEYS=1 brings the old binds back)"
        );
    }
    off
}

pub(crate) fn note_injected() {
    INJECTED.store(true, Ordering::Relaxed);
}

/// Taken by `crate::menumappings` at the start of the mapper's update.
pub(crate) fn take_recompile() -> bool {
    RECOMPILE.swap(false, Ordering::AcqRel)
}

/// A compile is asked for and not done yet (not taken).
pub(crate) fn recompile_asked() -> bool {
    RECOMPILE.load(Ordering::Acquire)
}

/// Bindings with other keys than the mapper has, counted when `apply` was asked.
pub(crate) fn queued_changes() -> u32 {
    QUEUED_CHANGES.load(Ordering::Relaxed)
}

/// How many `bindings` have other keys than `before` (by id; one missing
/// from `before` counts if it has a key).
fn changed_since(before: &HashMap<String, [Option<u32>; 2]>, bindings: &[Binding]) -> usize {
    bindings
        .iter()
        .filter(|b| match before.get(&b.id) {
            Some(keys) => *keys != b.keys,
            None => b.keys.iter().any(Option::is_some),
        })
        .count()
}

/// The keys going into the mapper now (each [`plan`]).
fn note_in_mapper(bindings: &[Binding]) {
    let mut m = IN_MAPPER.lock().unwrap_or_else(|e| e.into_inner());
    m.clear();
    m.extend(bindings.iter().map(|b| (b.id.clone(), b.keys)));
}

fn table() -> std::sync::MutexGuard<'static, Table> {
    TABLE.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------------------
// Routes by context: the aliases.
// ---------------------------------------------------------------------------

/// The aliases given so far: (key, route, alias), in the order given.
static ALIASES: Mutex<Vec<(u32, Route, u32)>> = Mutex::new(Vec::new());
static ALIASES_FULL_LOGGED: AtomicBool = AtomicBool::new(false);

/// The alias of `key` on `route`, given on the first ask; `None` when the
/// range is used up (the slot then stays on the key) or for the wheel, the
/// mouse's axes and Esc (a mouse button reaches the mapper as the alias, a key).
fn alias_for(key: u32, route: &Route) -> Option<u32> {
    if (key >= 0x100 && !(MOUSE_FIRST..MOUSE_BUTTONS_END).contains(&key)) || key == KEY_ESCAPE || key == KEY_ESC_GAME || is_alias(key) {
        return None;
    }
    let mut list = ALIASES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&(_, _, alias)) = list.iter().find(|(k, r, _)| *k == key && r == route) {
        return Some(alias);
    }
    let Some(&alias) = ALIAS_CODES.get(list.len()) else {
        if !ALIASES_FULL_LOGGED.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                key = %key_name(key),
                route = %route.text(),
                aliases = ALIAS_CODES.len(),
                "keymap: route: no alias left (all used up): the key stays on its own parameter"
            );
        }
        return None;
    };
    list.push((key, route.clone(), alias));
    drop(list);
    tracing::info!(
        key = %key_name(key),
        route = %route.text(),
        alias = format_args!("{alias:#x}"),
        "keymap: route by context: the key reaches the mapper as this alias while the route holds"
    );
    Some(alias)
}

/// Gives the aliases of every routed key of `bindings` (before planning or
/// checking: an unrouted binding of a routed key goes on its context
/// aliases too) and notes the prompt routes' actions and markers.
fn register_routes(bindings: &[Binding]) {
    for b in bindings {
        if let Some(r) = &b.route {
            for &k in b.keys.iter().flatten().filter(|&&k| r.applies_to(k)) {
                alias_for(k, r);
            }
        }
        if let Some((key, rule)) = &b.prompt_route {
            alias_for(*key, &prompt_route_of(b.action_hash));
            // `MARKER@MS`: the rule's own window (a prompt the title rebuilds
            // less often than "Arrombar"); without it, the common window.
            let (marker, window) = match rule.split_once('@') {
                Some((m, ms)) => (m.trim(), ms.trim().parse::<u64>().ok().map(|ms| ms * 1000)),
                None => (rule.as_str(), None),
            };
            PROMPT_RULES.lock().unwrap_or_else(|e| e.into_inner()).insert(b.action_hash, marker.to_owned());
            let mut own_windows = PROMPT_WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
            match window {
                Some(w) => own_windows.insert(b.action_hash, w),
                None => own_windows.remove(&b.action_hash),
            };
        }
    }
}

fn prompt_route_of(action: u32) -> Route {
    Route { not: false, contexts: Vec::new(), prompt: Some(action), state: None, exclusive: false }
}

// ---------------------------------------------------------------------------
// Routes by prompt: the prompts on screen.
// ---------------------------------------------------------------------------

/// A prompt counts as on screen when the title built it this recently (it
/// rebuilds a shown prompt many times a second: 0x47496305 "Arrombar" 11-29
/// times a second). `LARP_PROMPT_ROUTE_MS` changes it.
pub(crate) const PROMPT_WINDOW_US: u64 = 250_000;
static PROMPT_WINDOW: LazyLock<u64> = LazyLock::new(|| {
    std::env::var("LARP_PROMPT_ROUTE_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map_or(PROMPT_WINDOW_US, |ms| ms * 1000)
});
/// The actions with a route by prompt and the marker their prompt's text must have.
static PROMPT_RULES: LazyLock<Mutex<HashMap<u32, String>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
/// When each of those actions' prompt (with the marker) was last built.
static PROMPTS_SEEN: LazyLock<Mutex<HashMap<u32, u64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
/// The rules with a window of their own (column 16 `KEY:MARKER@MS`, µs).
static PROMPT_WINDOWS: LazyLock<Mutex<HashMap<u32, u64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
/// The largest gap seen between two builds of each watched prompt while it
/// stayed on screen (gaps under 2 s), for sizing the windows; logged when it grows.
static PROMPT_GAP_MAX: LazyLock<Mutex<HashMap<u32, u64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static PROMPT_GAP_LINES: AtomicU32 = AtomicU32::new(0);
const PROMPT_GAP_LINES_MAX: u32 = 40;

/// How long after its last build `action`'s prompt still counts as on
/// screen: its rule's own window, else the common one.
pub(crate) fn prompt_window(action: u32) -> u64 {
    PROMPT_WINDOWS.lock().unwrap_or_else(|e| e.into_inner()).get(&action).copied().unwrap_or(*PROMPT_WINDOW)
}

fn now_us() -> u64 {
    static START: LazyLock<std::time::Instant> = LazyLock::new(std::time::Instant::now);
    u64::try_from(START.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// Some action of the table has a route by prompt (`crate::promptroute`
/// then notes the prompts).
pub(crate) fn prompt_routes_wanted() -> bool {
    requested() && table().bindings.iter().any(|b| b.prompt_route.is_some())
}

/// Some binding of the table has a route by the player's state
/// (`crate::playerstate` then reads the state at each mapper update even
/// without `LARP_PLAYER_STATE_PROBE=1`, which is only its log).
pub(crate) fn state_routes_wanted() -> bool {
    requested() && table().bindings.iter().any(|b| b.route.as_ref().is_some_and(|r| r.state.is_some()))
}

/// The prompt builder gave this action's token: a watched action (cheap check first).
pub(crate) fn prompt_watched(action: u32) -> bool {
    PROMPT_RULES.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&action)
}

/// The title built a prompt of `action` with this text (`crate::promptroute`):
/// with the rule's marker in it, the prompt is on screen now.
pub(crate) fn note_prompt(action: u32, text: &str) {
    let ok = PROMPT_RULES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&action)
        .is_some_and(|marker| marker.is_empty() || text.contains(marker.as_str()));
    if ok {
        let now = now_us();
        let before = PROMPTS_SEEN.lock().unwrap_or_else(|e| e.into_inner()).insert(action, now);
        if let Some(gap) = before.map(|at| now.saturating_sub(at)).filter(|&g| g < 2_000_000) {
            let mut max = PROMPT_GAP_MAX.lock().unwrap_or_else(|e| e.into_inner());
            let largest = max.entry(action).or_insert(0);
            if gap > *largest {
                *largest = gap;
                if PROMPT_GAP_LINES.fetch_add(1, Ordering::Relaxed) < PROMPT_GAP_LINES_MAX {
                    tracing::info!(
                        action = format_args!("{action:#010x}"),
                        gap_ms = gap / 1000,
                        window_ms = prompt_window(action) / 1000,
                        "keymap: route by prompt: the largest gap so far between two builds of the prompt on screen"
                    );
                }
            }
        }
    }
}

/// The watched prompts and how long ago each was built (µs).
pub(crate) fn prompts_seen() -> Vec<(u32, u64)> {
    let now = now_us();
    PROMPTS_SEEN.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|(&a, &at)| (a, now.saturating_sub(at))).collect()
}

// ---------------------------------------------------------------------------
// Esc by prompt: an Esc "back" the title shows or reads now.
// ---------------------------------------------------------------------------
//
// Measured (0.7.1-kbm, an animation with another character): the title's
// help showed `INPUT_GAME_MENU_CANCEL` as Esc while no context on owned it
// (the game menu contexts that do came on only for moments), so rule R2
// sent the pause and the cancel never got the key. While the title builds
// a prompt of an Esc "back", draws its icon or reads its binding, Esc is
// that "back" (`crate::nativekbm::esc_route`).

/// How the title showed it wants an Esc "back" now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EscSeen {
    /// A prompt with the action was built (`crate::promptroute`, `0xbb77e0`).
    Prompt,
    /// The action's icon was looked up (`crate::prompticons`).
    Icon,
    /// A reader of the title looked up the action's binding
    /// (`crate::prompticons`, `0x50c420`).
    Read,
}

impl EscSeen {
    const ALL: [Self; 3] = [Self::Prompt, Self::Icon, Self::Read];

    fn index(self) -> usize {
        match self {
            Self::Prompt => 0,
            Self::Icon => 1,
            Self::Read => 2,
        }
    }

    pub(crate) fn text(self) -> &'static str {
        match self {
            Self::Prompt => "built a prompt of",
            Self::Icon => "drew the icon of",
            Self::Read => "read the binding of",
        }
    }
}

/// `LARP_ESC_BY_PROMPT` (`larp_core::switch`; on unless set off).
static ESC_BY_PROMPT: LazyLock<bool> =
    LazyLock::new(|| larp_core::switch::tri("LARP_ESC_BY_PROMPT").unwrap_or(true));

/// Esc goes to an Esc "back" the title shows or reads now (on unless
/// `LARP_ESC_BY_PROMPT` is set off), with the key table in use.
pub(crate) fn esc_by_prompt_wanted() -> bool {
    requested() && *ESC_BY_PROMPT
}

/// The Esc "backs" (rule R2's, given by `crate::contextprobe` from
/// [`esc_cancel_actions`]: no lock of the key table in the title's hooks)
/// and when the title last showed each one, per [`EscSeen`] (µs, 0 = never).
struct EscBacks {
    actions: Vec<u32>,
    seen: Vec<(u32, [u64; 3])>,
}

static ESC_BACKS: Mutex<EscBacks> = Mutex::new(EscBacks { actions: Vec::new(), seen: Vec::new() });

/// Rule R2's Esc "backs" changed (`crate::contextprobe`, on a keymap change).
pub(crate) fn esc_backs_are(actions: &[u32]) {
    let mut backs = ESC_BACKS.lock().unwrap_or_else(|e| e.into_inner());
    if backs.actions != actions {
        backs.actions = actions.to_vec();
        backs.seen.retain(|(a, _)| actions.contains(a));
    }
}

/// The title showed `action` (any action: only the Esc "backs" are kept).
pub(crate) fn note_esc_back(action: u32, how: EscSeen) {
    if action == 0 || !*ESC_BY_PROMPT {
        return;
    }
    let mut backs = ESC_BACKS.lock().unwrap_or_else(|e| e.into_inner());
    if !backs.actions.contains(&action) {
        return;
    }
    let now = now_us().max(1);
    match backs.seen.iter_mut().find(|(a, _)| *a == action) {
        Some((_, at)) => at[how.index()] = now,
        None => {
            let mut at = [0; 3];
            at[how.index()] = now;
            backs.seen.push((action, at));
        }
    }
}

/// The most recent of `seen` within `window` µs of `now`: (action, how, age).
fn esc_back_latest(seen: &[(u32, [u64; 3])], now: u64, window: u64) -> Option<(u32, EscSeen, u64)> {
    seen.iter()
        .flat_map(|&(action, at)| {
            EscSeen::ALL.into_iter().filter_map(move |how| {
                let t = at[how.index()];
                (t != 0).then(|| (action, how, now.saturating_sub(t)))
            })
        })
        .filter(|&(_, _, age)| age <= window)
        .min_by_key(|&(_, _, age)| age)
}

/// The Esc "back" the title showed in the last [`PROMPT_WINDOW_US`]
/// (`LARP_PROMPT_ROUTE_MS`), the most recent: (action, how, age µs).
pub(crate) fn esc_back_on_screen() -> Option<(u32, EscSeen, u64)> {
    if !*ESC_BY_PROMPT {
        return None;
    }
    let backs = ESC_BACKS.lock().unwrap_or_else(|e| e.into_inner());
    esc_back_latest(&backs.seen, now_us(), *PROMPT_WINDOW)
}

/// The Esc "backs" the title showed in the last 10 s, for the Esc line:
/// `INPUT_GAME_MENU_CANCEL (prompt 120 ms, icon -, read 30 ms)`.
pub(crate) fn esc_backs_seen_text() -> String {
    const RECENT_US: u64 = 10_000_000;
    let now = now_us();
    let backs = ESC_BACKS.lock().unwrap_or_else(|e| e.into_inner());
    let parts: Vec<String> = backs
        .seen
        .iter()
        .filter(|(_, at)| at.iter().any(|&t| t != 0 && now.saturating_sub(t) <= RECENT_US))
        .map(|&(action, at)| {
            let age = |t: u64| if t == 0 { "-".to_owned() } else { format!("{} ms", now.saturating_sub(t) / 1000) };
            format!(
                "{} (prompt {}, icon {}, read {})",
                action_by_hash_text(action),
                age(at[0]),
                age(at[1]),
                age(at[2])
            )
        })
        .collect();
    if parts.is_empty() { "none".to_owned() } else { parts.join("; ") }
}

fn action_by_hash_text(action: u32) -> String {
    crate::actionnames::action_by_hash(action).map_or_else(|| format!("{action:#010x}"), str::to_owned)
}

static PROMPT_ROUTE_LINES: AtomicU32 = AtomicU32::new(0);
const PROMPT_ROUTE_LINES_MAX: u32 = 40;

/// The aliases of a key with their routes, in the order given (the first
/// route that holds wins at a press).
pub(crate) fn aliases_of_key(key: u32) -> Vec<(u32, Route)> {
    ALIASES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|(k, _, _)| *k == key)
        .map(|(_, r, a)| (*a, r.clone()))
        .collect()
}

/// The key an alias stands for.
pub(crate) fn alias_key(param: u32) -> Option<u32> {
    ALIASES.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(_, _, a)| *a == param).map(|(k, _, _)| *k)
}

/// Some route has this key.
pub(crate) fn has_routes(key: u32) -> bool {
    ALIASES.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(k, _, _)| *k == key)
}

/// [`route_param_with`] with the player's state now (`crate::playerstate`,
/// read at each mapper update when a state route exists).
pub(crate) fn route_param(key: u32, on: &[u32], prompts: &[(u32, u64)]) -> u32 {
    route_param_with(key, on, prompts, crate::input_state::player_bits())
}

/// The input context on while the title's script wheel (the character wheel
/// `Alt` opens, on foot and in a vehicle) is shown: the one of the actions
/// `INPUT_SHOW_SWITCH_CHARACTER`, `INPUT_SWITCH_CHARACTER` and `INPUT_SCRIPT_R*`
/// (seen in the log: `?(0x4c3e62d7)` on beside `OnFoot` / `InVehicle`).
const SCRIPT_WHEEL_CONTEXT: u32 = 0x4c3e_62d7;

/// `InVehicle`: with the script wheel on, the context routes go as on foot.
const IN_VEHICLE_CONTEXT: u32 = 0x579f_fac8;

static STATE_ROUTE_LINES: AtomicU32 = AtomicU32::new(0);
const STATE_ROUTE_LINES_MAX: u32 = 40;

/// The parameter a press of `key` goes to the mapper as: the alias of the
/// first of its state routes that holds with the contexts `on` and the
/// player's state `bits` (armed always aims, even with a prompt on
/// screen), else the alias of the only action of its routes by prompt with
/// a prompt on screen (`prompts`: action, µs since built; none or two: no
/// prompt route), else the alias of the first of its context routes that
/// holds with the contexts `on`, else the key.
pub(crate) fn route_param_with(key: u32, on: &[u32], prompts: &[(u32, u64)], bits: u32) -> u32 {
    let aliases = aliases_of_key(key);
    // The title's script wheel (the character wheel `Alt` opens) is on: its
    // "Confirm" is the right button as `INPUT_SCRIPT_RRIGHT`, which is not on
    // a state route's exclusive alias. In the car the state routes (aim armed,
    // lock on unarmed) would take the press first, so they stand down while
    // the wheel is on and the button goes as itself, as it does on foot.
    let script_wheel = on.contains(&SCRIPT_WHEEL_CONTEXT);
    if script_wheel
        && aliases.iter().any(|(_, r)| r.state.is_some())
        && STATE_ROUTE_LINES.fetch_add(1, Ordering::Relaxed) < STATE_ROUTE_LINES_MAX
    {
        tracing::info!(
            "route by state: key={} stands down, the script wheel ({SCRIPT_WHEEL_CONTEXT:#x}) is on",
            key_name(key)
        );
    }
    if let Some((alias, r)) = aliases.iter().find(|(_, r)| !script_wheel && r.holds_state(on, bits)) {
        if STATE_ROUTE_LINES.fetch_add(1, Ordering::Relaxed) < STATE_ROUTE_LINES_MAX {
            tracing::info!(
                "route by state: key={} -> {alias:#x} ({}; state {}; contexts on {:08x?})",
                key_name(key),
                r.text(),
                crate::input_state::bits_text(bits),
                on
            );
        }
        return *alias;
    }
    let shown: Vec<(u32, u32, u64)> = aliases
        .iter()
        .filter_map(|(alias, r)| {
            let action = r.prompt?;
            let window = prompt_window(action);
            prompts.iter().find(|(a, ago)| *a == action && *ago <= window).map(|&(_, ago)| (*alias, action, ago))
        })
        .collect();
    let logs = || PROMPT_ROUTE_LINES.fetch_add(1, Ordering::Relaxed) < PROMPT_ROUTE_LINES_MAX;
    match shown.as_slice() {
        &[(alias, action, ago)] => {
            if logs() {
                tracing::info!(
                    "route by prompt: key={} -> action={} (prompt seen {} ms ago)",
                    key_name(key),
                    crate::actionnames::action_by_hash(action).map_or_else(|| format!("{action:#010x}"), str::to_owned),
                    ago / 1000
                );
            }
            return alias;
        }
        [_, _, ..] => {
            if logs() {
                tracing::info!(
                    "route by prompt: key={} -> the table's own (prompts of {} actions on screen: {})",
                    key_name(key),
                    shown.len(),
                    shown.iter().map(|(_, a, ago)| format!("{a:#010x} {} ms ago", ago / 1000)).collect::<Vec<_>>().join(", ")
                );
            }
        }
        [] => {}
    }
    // The wheel is on in the car: its "switch" (`INPUT_SWITCH_CHARACTER`, Q)
    // is on the off-car alias, so the context routes go as on foot while it
    // shows (in the car Q would be the vehicle menu's alias, without it).
    let on_foot_view: Vec<u32>;
    let on = if script_wheel && on.contains(&IN_VEHICLE_CONTEXT) {
        on_foot_view = on.iter().copied().filter(|&c| c != IN_VEHICLE_CONTEXT).collect();
        &on_foot_view[..]
    } else {
        on
    };
    aliases
        .into_iter()
        .find(|(_, r)| r.prompt.is_none() && r.state.is_none() && r.holds(on))
        .map_or(key, |(alias, _)| alias)
}

/// The routed parameter of a binding's key (`None`: the key goes as itself):
/// by prompt first, then by its route (context or state) if it is for that key.
pub(crate) fn routed_param(b: &Binding, key: u32) -> Option<u32> {
    prompt_param(b, key).or_else(|| b.route.as_ref().filter(|r| r.applies_to(key)).and_then(|r| alias_for(key, r)))
}

/// The parameter chosen at each key's press, for its release (as Esc's
/// route): a key held while the contexts change (into the car with Q held)
/// is released where it was pressed.
pub(crate) struct RouteMemory([AtomicU32; 0x100 + (MOUSE_BUTTONS_END - MOUSE_FIRST) as usize]);

impl RouteMemory {
    pub(crate) const fn new() -> Self {
        Self([const { AtomicU32::new(0) }; 0x100 + (MOUSE_BUTTONS_END - MOUSE_FIRST) as usize])
    }

    /// The parameter of this press (chosen now, kept) or release (the kept
    /// one; the key if no press was seen) of `key` (a key, or a mouse button
    /// after the 256 keys).
    pub(crate) fn param(&self, key: u32, pressed: bool, on: &[u32], prompts: &[(u32, u64)]) -> u32 {
        let index = match key {
            0..0x100 => key,
            MOUSE_FIRST..MOUSE_BUTTONS_END => 0x100 + (key - MOUSE_FIRST),
            _ => return key,
        };
        let Some(cell) = usize::try_from(index).ok().and_then(|i| self.0.get(i)) else {
            return key;
        };
        if pressed {
            let p = route_param(key, on, prompts);
            cell.store(p, Ordering::Relaxed);
            p
        } else {
            match cell.swap(0, Ordering::Relaxed) {
                0 => key,
                p => p,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Names.
// ---------------------------------------------------------------------------

/// The key's name for files and logs (`KEY_SPACE`, `MOUSE_LEFT`).
pub fn key_name(param: u32) -> String {
    if param == KEY_ESC_GAME {
        return "KEY_ESC_GAME(0xe8)".to_owned();
    }
    if is_alias(param)
        && let Some((key, route)) = ALIASES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(_, _, a)| *a == param)
            .map(|(k, r, _)| (*k, r.clone()))
    {
        return format!("{}@{}({param:#x})", key_name(key), route.text());
    }
    inputnames::first_name(param).map_or_else(|| format!("{param:#x}"), str::to_owned)
}

/// A key from a name: `KEY_SPACE`, `SPACE`, `Space`, `MOUSE_LEFT`, `W`.
pub fn parse_key(name: &str) -> Option<u32> {
    let n = name.trim();
    if n.is_empty() {
        return None;
    }
    let p = inputnames::param_by_name(n).or_else(|| inputnames::param_by_name(&format!("KEY_{n}")))?;
    (p < 0x100 || (MOUSE_FIRST..MOUSE_END).contains(&p)).then_some(p)
}

/// The keys a binding can take (the remapping screen's list).
pub fn bindable_keys() -> Vec<(u32, String)> {
    let mut out: Vec<(u32, String)> = (0u32..0x100)
        .chain(MOUSE_FIRST..MOUSE_END)
        .filter(|&p| p != KEY_ESC_GAME && !is_alias(p))
        .filter_map(|p| inputnames::first_name(p).map(|n| (p, n.to_owned())))
        .collect();
    out.dedup_by_key(|(p, _)| *p);
    out
}

// ---------------------------------------------------------------------------
// The default table and the user's file.
// ---------------------------------------------------------------------------

fn parse_default(text: &str) -> (Vec<Binding>, Vec<String>) {
    let mut out = Vec::new();
    let mut bad = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 8 {
            bad.push(format!("line {}: {} columns", n + 1, f.len()));
            continue;
        }
        let id = f[1].trim();
        let (action, dir) = match id.split_once(':') {
            Some((a, "UP")) => (a, Dir::Up),
            Some((a, "DOWN")) => (a, Dir::Down),
            Some((a, "LEFT")) => (a, Dir::Left),
            Some((a, "RIGHT")) => (a, Dir::Right),
            Some(_) => {
                bad.push(format!("line {}: id {id}", n + 1));
                continue;
            }
            None => (id, Dir::Button),
        };
        let action_hash = match action.strip_prefix("0x") {
            Some(hex) => match u32::from_str_radix(hex, 16) {
                Ok(h) => h,
                Err(_) => {
                    bad.push(format!("line {}: hash {action}", n + 1));
                    continue;
                }
            },
            None => joaat(action),
        };
        let pad = f[5].trim().to_owned();
        let (axis, default_flags) = match pad.split_once('/') {
            Some((a, fl)) => (inputnames::param_by_name(a).unwrap_or(0), fl.parse::<u8>().unwrap_or(2)),
            None => (0, 0),
        };
        if dir != Dir::Button && !(0x3010..=0x3013).contains(&axis) {
            bad.push(format!("line {}: {id} has no stick ({pad})", n + 1));
            continue;
        }
        let mut key = |s: &str| -> Option<u32> {
            let s = s.trim();
            if s.is_empty() {
                return None;
            }
            let k = parse_key(s);
            if k.is_none() {
                bad.push(format!("line {}: key {s}", n + 1));
            }
            k
        };
        let defaults = [key(f[2]), key(f[3])];
        out.push(Binding {
            group: f[0].trim().to_owned(),
            id: id.to_owned(),
            action: action.to_owned(),
            action_hash,
            dir,
            axis: if dir == Dir::Button { 0 } else { axis },
            default_flags,
            pad,
            contexts: f[6].split(',').filter(|s| !s.is_empty()).map(str::to_owned).collect(),
            origin: f[4].trim().to_owned(),
            note: f[7].trim().to_owned(),
            pcref_like: f.get(8).is_some_and(|v| {
                let v = v.trim();
                v == "1" || (!v.is_empty() && v.bytes().all(|c| c == b'r' || c == b'b'))
            }),
            key_from: f.get(8).map_or([b'0'; 2], |v| {
                let v = v.trim().as_bytes();
                if v == b"1" {
                    [b'r'; 2]
                } else {
                    [v.first().copied().unwrap_or(b'0'), v.get(1).copied().unwrap_or(b'0')]
                }
            }),
            own_contexts: f
                .get(9)
                .map(|v| v.split(',').filter_map(|h| u32::from_str_radix(h.trim(), 16).ok()).collect())
                .unwrap_or_default(),
            prompt_name: f.get(11).map(|v| v.trim().to_owned()).unwrap_or_default(),
            label: f.get(12).map(|v| v.trim().to_owned()).unwrap_or_default(),
            sources: f
                .get(10)
                .map(|v| v.split(',').filter_map(|h| u32::from_str_radix(h.trim(), 16).ok()).collect())
                .unwrap_or_default(),
            buttons: f
                .get(13)
                .map(|v| v.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect())
                .unwrap_or_default(),
            route: f.get(14).and_then(|v| Route::parse(v)),
            prompt_route: f.get(15).and_then(|v| {
                let (key, marker) = v.trim().split_once(':')?;
                Some((parse_key(key)?, marker.trim().to_owned()))
            }),
            defaults,
            keys: defaults,
        });
    }
    (out, bad)
}

/// Where the user's file is: `LARP_KEYMAP_FILE`, else `keymappings.xml` in
/// Vodka's folder (the one `vodka.exe` is in, beside `launcher-config.json`).
fn user_path() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("LARP_KEYMAP_FILE") {
        let p = p.trim();
        if !p.is_empty() {
            return Some(PathBuf::from(p));
        }
    }
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.join("keymappings.xml"))
}

/// The `<Item key="...">` entries of a `CustomMappings` file: id -> two slots.
fn parse_user(text: &str) -> Result<Vec<(String, [Option<String>; 2])>, String> {
    /// The tags and texts of the file (no entities, no comments: what a `CustomMappings` file holds).
    #[derive(Debug, PartialEq)]
    enum Tok {
        Open(String, Option<String>),
        Empty(String),
        Close(String),
        Text(String),
    }
    let mut toks = Vec::new();
    let mut rest = text;
    while let Some(lt) = rest.find('<') {
        let txt = rest[..lt].trim();
        if !txt.is_empty() {
            toks.push(Tok::Text(txt.to_owned()));
        }
        let gt = rest[lt..].find('>').ok_or("unterminated tag")? + lt;
        let tag = rest[lt + 1..gt].trim();
        rest = &rest[gt + 1..];
        if tag.starts_with('?') || tag.starts_with('!') {
            continue;
        }
        if let Some(name) = tag.strip_prefix('/') {
            toks.push(Tok::Close(name.trim().to_owned()));
            continue;
        }
        let (body, empty) = match tag.strip_suffix('/') {
            Some(b) => (b.trim(), true),
            None => (tag, false),
        };
        let name = body.split_whitespace().next().unwrap_or("").to_owned();
        let key = body
            .find("key=\"")
            .and_then(|at| body[at + 5..].split('"').next())
            .map(str::to_owned);
        toks.push(if empty { Tok::Empty(name) } else { Tok::Open(name, key) });
    }
    let start = toks
        .iter()
        .position(|t| matches!(t, Tok::Open(n, _) | Tok::Empty(n) if n == "Actions"))
        .ok_or("no <Actions>")?;
    if matches!(toks[start], Tok::Empty(_)) {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    let mut i = start + 1;
    let item = |t: Option<&Tok>| matches!(t, Some(Tok::Open(n, None)) if n == "Item");
    let close = |t: Option<&Tok>| matches!(t, Some(Tok::Close(n)) if n == "Item");
    while let Some(tok) = toks.get(i) {
        let id = match tok {
            Tok::Close(n) if n == "Actions" => break,
            Tok::Open(n, Some(key)) if n == "Item" => key.clone(),
            other => return Err(format!("unexpected {other:?} in <Actions>")),
        };
        i += 1;
        let mut slots: [Option<String>; 2] = [None, None];
        for slot in &mut slots {
            match toks.get(i) {
                Some(Tok::Empty(n)) if n == "Item" => i += 1,
                t if item(t) => {
                    i += 1;
                    // `<Item>KEY</Item>` entries; the first is the key (more = a chord).
                    while item(toks.get(i)) {
                        if let (Some(Tok::Text(k)), true) = (toks.get(i + 1), close(toks.get(i + 2))) {
                            if slot.is_none() {
                                *slot = Some(k.clone());
                            }
                            i += 3;
                        } else {
                            return Err(format!("{id}: a key is not <Item>KEY</Item>"));
                        }
                    }
                    if !close(toks.get(i)) {
                        return Err(format!("{id}: slot not closed"));
                    }
                    i += 1;
                }
                other => return Err(format!("{id}: slot is {other:?}")),
            }
        }
        if !close(toks.get(i)) {
            return Err(format!("{id}: not two slots"));
        }
        i += 1;
        out.push((id, slots));
    }
    Ok(out)
}

fn render_user(bindings: &[Binding]) -> String {
    let mut s = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r\n\r\n<CustomMappings>\r\n");
    let diffs: Vec<&Binding> = bindings.iter().filter(|b| b.differs()).collect();
    if diffs.is_empty() {
        s.push_str("  <Actions />\r\n");
    } else {
        s.push_str("  <Actions>\r\n");
        for b in diffs {
            s.push_str(&format!("    <Item key=\"{}\">\r\n", b.id));
            for k in b.keys {
                match k {
                    Some(k) => s.push_str(&format!("      <Item>\r\n        <Item>{}</Item>\r\n      </Item>\r\n", key_name(k))),
                    None => s.push_str("      <Item />\r\n"),
                }
            }
            s.push_str("    </Item>\r\n");
        }
        s.push_str("  </Actions>\r\n");
    }
    s.push_str("</CustomMappings>\r\n");
    s
}

fn load() -> Table {
    let (bindings, bad) = parse_default(DEFAULT_TSV);
    if !bad.is_empty() {
        tracing::warn!(count = bad.len(), first = %bad.iter().take(6).cloned().collect::<Vec<_>>().join("; "), "keymap: lines of the default table not used");
    }
    let by_id: HashMap<String, usize> = bindings.iter().enumerate().map(|(i, b)| (b.id.clone(), i)).collect();
    let mut t = Table {
        mapped: vec![false; bindings.len()],
        bindings,
        by_id,
        path: user_path(),
    };
    let with_keys = t.bindings.iter().filter(|b| b.keys.iter().any(Option::is_some)).count();
    let mut origins: HashMap<&str, usize> = HashMap::new();
    for b in &t.bindings {
        *origins.entry(b.origin.as_str()).or_default() += 1;
    }
    let mut origins: Vec<String> = origins.into_iter().map(|(o, n)| format!("{o}={n}")).collect();
    origins.sort();
    tracing::info!(
        bindings = t.bindings.len(),
        with_keys,
        origins = %origins.join(","),
        "keymap: default table (keymap_default.tsv: the default PC layout keys by action, the title's choices, sticks, pad roles)"
    );
    if let Some(path) = t.path.clone() {
        match std::fs::read_to_string(&path) {
            Ok(text) => match parse_user(text.trim_start_matches('\u{feff}')) {
                Ok(entries) => {
                    let mut used = 0usize;
                    let mut unknown = Vec::new();
                    for (id, slots) in entries {
                        let Some(&i) = t.by_id.get(&id) else {
                            unknown.push(id);
                            continue;
                        };
                        let keys = slots.map(|s| s.and_then(|n| parse_key(&n)));
                        t.bindings[i].keys = keys;
                        used += 1;
                    }
                    tracing::info!(
                        path = %path.display(),
                        differences = used,
                        unknown = %unknown.join(","),
                        "keymap: user key mappings read (only what differs from the table)"
                    );
                }
                Err(why) => tracing::warn!(path = %path.display(), why, "keymap: the user key mappings file is not as the default PC layout's CustomMappings: not used"),
            },
            Err(_) => tracing::info!(path = %path.display(), "keymap: no user key mappings file (the table as is)"),
        }
    }
    register_routes(&t.bindings);
    let c = conflicts_of(&t.bindings);
    {
        tracing::info!(
            real_conflicts = c.len(),
            sample = %c.iter().take(12).map(|c| format!("{} {} x {} ({})", c.key, c.first, c.second, c.group)).collect::<Vec<_>>().join("; "),
            "keymap: REAL conflicts (keys on two actions a context of the title has together, different pad buttons, not the default PC layout's own sharing; 0 with the table as is)"
        );
    }
    t
}

// ---------------------------------------------------------------------------
// The API for the remapping screen.
// ---------------------------------------------------------------------------

/// The bindings, in the table's order (group by group).
pub fn bindings() -> Vec<Binding> {
    table().bindings.clone()
}

/// Puts `key` (`None`: none) in `slot` (0 or 1) of binding `id`. Takes
/// effect with [`apply`]; kept with [`save`].
pub fn set_key(id: &str, slot: usize, key: Option<u32>) -> Result<(), String> {
    if slot > 1 {
        return Err(format!("slot {slot}: 0 or 1"));
    }
    if let Some(k) = key
        && !(k < 0x100 && k != KEY_ESC_GAME && !is_alias(k) || (MOUSE_FIRST..MOUSE_END).contains(&k))
    {
        return Err(format!("{k:#x} is not a key or a mouse button"));
    }
    let mut t = table();
    let i = *t.by_id.get(id).ok_or_else(|| format!("no binding {id}"))?;
    t.bindings[i].keys[slot] = key;
    bump();
    tracing::debug!(id, slot, key = %key.map_or_else(|| "none".to_owned(), key_name), "keymap: key changed (apply() puts it in the mapper)");
    Ok(())
}

/// Back to the table's keys for `id`.
pub fn reset(id: &str) -> Result<(), String> {
    let mut t = table();
    let i = *t.by_id.get(id).ok_or_else(|| format!("no binding {id}"))?;
    t.bindings[i].keys = t.bindings[i].defaults;
    bump();
    Ok(())
}

/// Every binding back to the table's keys.
pub fn reset_all() {
    for b in &mut table().bindings {
        b.keys = b.defaults;
    }
    bump();
}

/// Not a player's action (scripts read the raw pad; minigames, replay,
/// multiplayer, touch, creator have contexts of their own).
fn not_player(name: &str) -> bool {
    [
        "SCRIPT", "REPLAY", "DEBUG", "_MP_", "MULTIPLAYER", "CREATOR", "TOUCH", "SPECTATE", "CHEAT", "DEPRECATED",
        "MINIGAME_", "HORSE", "CAMP_", "BENCHMARK", "LEADERBOARD", "PUSH_TO_TALK", "TEXT_CHAT",
        "ENDSCREEN", "CELLPHONE_CAMERA",
    ]
    .iter()
    .any(|w| name.contains(w))
}

/// The vehicle kind of a `INPUT_VEH_*` action (`""` = any vehicle), `None`
/// for the rest.
fn vehicle_kind(name: &str) -> Option<&str> {
    let rest = name.strip_prefix("INPUT_VEH_")?;
    let kind = rest.split('_').next().unwrap_or("");
    Some(
        if ["CAR", "BOAT", "FLY", "PUSHBIKE", "SUB", "DRAFT", "HANDCART", "BIKE", "PASSENGER", "HELI", "PLANE"].contains(&kind) {
            kind
        } else {
            ""
        },
    )
}

/// The way a menu's list scroll goes (`UP`/`DOWN`), for the bindings that
/// scroll a menu's list or text: the wheel is on both, as the default PC layout scrolls
/// its menus by the wheel.
fn menu_scroll(id: &str) -> Option<&'static str> {
    match id {
        "INPUT_GAME_MENU_RIGHT_AXIS_Y:UP"
        | "INPUT_GAME_MENU_SCROLL_FORWARD"
        | "INPUT_FRONTEND_RIGHT_AXIS_Y:UP"
        | "INPUT_HUD_QUICK_SELECT_STICK_UP" => Some("UP"),
        "INPUT_GAME_MENU_RIGHT_AXIS_Y:DOWN"
        | "INPUT_GAME_MENU_SCROLL_BACKWARD"
        | "INPUT_FRONTEND_RIGHT_AXIS_Y:DOWN"
        | "INPUT_HUD_QUICK_SELECT_STICK_DOWN" => Some("DOWN"),
        _ => None,
    }
}

/// The sets of the title's contexts MEASURED on together (the slots' tops,
/// read from the logs of test runs): hashes per line, before the first tab.
const MEASURED_TSV: &str = include_str!("keymap_contexts.tsv");

fn measured_sets() -> &'static [Vec<u32>] {
    static SETS: std::sync::LazyLock<Vec<Vec<u32>>> = std::sync::LazyLock::new(|| {
        MEASURED_TSV
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
            .map(|l| {
                l.split('\t')
                    .next()
                    .unwrap_or("")
                    .split(',')
                    .filter_map(|h| u32::from_str_radix(h.trim(), 16).ok())
                    .collect()
            })
            .collect()
    });
    &SETS
}

/// The pairs of actions MEASURED on together (`keymap_pairs.tsv`, read from
/// test-run logs: one key's press gave both
/// `just_pressed` in the same frame): the direct proof, also where the
/// contexts on top do not show it (OnFoot inherits entering and the melee
/// attack from its children).
const PAIRS_TSV: &str = include_str!("keymap_pairs.tsv");

fn measured_pairs() -> &'static HashSet<(u32, u32)> {
    static PAIRS: std::sync::LazyLock<HashSet<(u32, u32)>> = std::sync::LazyLock::new(|| {
        PAIRS_TSV
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
            .filter_map(|l| {
                let mut f = l.split('\t');
                let a = u32::from_str_radix(f.next()?.trim(), 16).ok()?;
                let b = u32::from_str_radix(f.next()?.trim(), 16).ok()?;
                Some(if a < b { (a, b) } else { (b, a) })
            })
            .collect()
    });
    &PAIRS
}

/// Where `key` comes from in a binding (its slot's `key_from`).
fn from_of(b: &Binding, key: u32) -> u8 {
    b.keys.iter().position(|&k| k == Some(key)).map_or(b'0', |i| b.key_from[i])
}

/// Whether two bindings are on AT THE SAME TIME: a context of the title both have as
/// their own, or one own context of each in a set measured on together.
/// Inheritance without a measurement does not count (planes, bikes,
/// parachute: to be measured).
fn on_together(a: &Binding, b: &Binding) -> bool {
    let pair = if a.action_hash < b.action_hash { (a.action_hash, b.action_hash) } else { (b.action_hash, a.action_hash) };
    if measured_pairs().contains(&pair) {
        return true;
    }
    if a.own_contexts.iter().any(|c| b.own_contexts.contains(c)) {
        return true;
    }
    measured_sets()
        .iter()
        .any(|set| a.own_contexts.iter().any(|c| set.contains(c)) && b.own_contexts.iter().any(|c| set.contains(c)))
}

/// Why two bindings on the same key are never on together (`None`: a real
/// conflict).
fn apparent(a: &Binding, b: &Binding, key: u32) -> Option<&'static str> {
    let pad = |x: &Binding| x.pad.split('/').next().unwrap_or("").to_owned();
    let (pa, pb) = (pad(a), pad(b));
    if !pa.is_empty() && pa == pb && a.sources.iter().any(|s| b.sources.contains(s)) {
        return Some("same pad button (the same named source of the pad)");
    }
    // The same digital button among the sources: the
    // pad fires both (LB: `TAB_LEFT` and `TAB_LEFT_ALT`), the key mirrors it.
    if a.buttons.iter().any(|x| b.buttons.contains(x)) {
        return Some("same pad button (a digital button both actions' sources have)");
    }
    if !on_together(a, b) {
        return Some("never on at the same time (own contexts, measured sets)");
    }
    if scope_zoom_out_on_wheel(a, b, key) || scope_zoom_out_on_wheel(b, a, key) {
        return Some("the scope's zoom on the wheel (down beside the next weapon and the accurate aim, as the default PC layout's wheel up beside the previous weapon)");
    }
    if menu_scroll(&a.id).is_some() && menu_scroll(&a.id) == menu_scroll(&b.id) {
        return Some("the same menu scroll, same way (the wheel scrolls the list, as the default PC layout)");
    }
    match (vehicle_kind(&a.action), vehicle_kind(&b.action)) {
        (Some(x), Some(y)) if (!x.is_empty() || !y.is_empty()) && x != y => return Some("other vehicle kinds"),
        _ => {}
    }
    if a.action.contains("SCRIPTED_FLY") || b.action.contains("SCRIPTED_FLY") || not_player(&a.action) || not_player(&b.action) {
        return Some("script or minigame action");
    }
    // Sharing a key is proven only by the game the key comes from in BOTH.
    let (fa, fb) = (from_of(a, key), from_of(b, key));
    if matches!(fa, b'r' | b'b') && matches!(fb, b'r' | b'b') {
        return Some("The default PC layout has both on the key");
    }
    if matches!(fa, b'g' | b'b') && matches!(fb, b'g' | b'b') {
        return Some("the classic PC layout has both on the key");
    }
    let stick = |p: &str| p == "PAD_LX" || p == "PAD_LY";
    let trigger = |p: &str| p == "PAD_R2" || p == "PAD_L2";
    if (stick(&pa) && trigger(&pb)) || (stick(&pb) && trigger(&pa)) {
        return Some("walking stick and a trigger (W walks and accelerates, as on the classic PC layout)");
    }
    if (pa == "PAD_LX" || pa == "PAD_LY") && (pb == "PAD_LX" || pb == "PAD_LY") {
        return Some("the same way of the left stick (the pad moves both)");
    }
    if a.action.starts_with("0x") && b.action.starts_with("0x") && a.origin == "role" && b.origin == "role" {
        return Some("both by the pad button's role");
    }
    None
}

/// The scope's zoom out on the wheel down (the Native K&M fork on Vodka:
/// the zoom left `[` / `]` for the wheel), beside the wheel down's on-foot
/// actions: the mirror of the default PC layout's wheel up, zoom in beside
/// the previous weapon. Only these pairs, so any other clash still counts.
fn scope_zoom_out_on_wheel(zoom: &Binding, other: &Binding, key: u32) -> bool {
    zoom.id == "INPUT_SNIPER_ZOOM:DOWN"
        && key_name(key) == "MOUSE_WHEEL_DOWN"
        && matches!(other.id.as_str(), "INPUT_ACCURATE_AIM" | "INPUT_NEXT_WEAPON" | "INPUT_SELECT_NEXT_WEAPON")
}

/// The classic PC layout: E is the
/// car's horn and "interact" on foot (the actions that had E before that
/// layout, out of the vehicles): never a conflict between the two.
fn horn_and_interact(a: &Binding, b: &Binding, key: u32) -> bool {
    const KEY_E: u32 = 0x45;
    let interact = |x: &Binding| x.origin != "classic" && !x.action.starts_with("INPUT_VEH_") && x.group != "InVehicle";
    key == KEY_E && ((a.action == "INPUT_VEH_HORN" && interact(b)) || (b.action == "INPUT_VEH_HORN" && interact(a)))
}

/// A pad mirror (`mirror`: the key another action of the same pad button
/// already has) adds no clash of its own: the pad's button already fires
/// that partner, so `m` beside `other` is only what the partner beside
/// `other` is, and that pair is accepted. Measured: INPUT_VEH_TRANSITION
/// (X only) in a mission prompt, R as X's other actions (melee, 0x18D32FBE),
/// next to INPUT_SHOP_SELL's R in InteractionLockOn as X's own R actions already are.
fn mirror_follows_partner(list: &[&Binding], m: &Binding, other: &Binding, key: u32) -> bool {
    if m.origin != "mirror" {
        return false;
    }
    list.iter().any(|p| {
        p.origin != "mirror"
            && p.action_hash != m.action_hash
            && p.action_hash != other.action_hash
            && p.buttons.iter().any(|x| m.buttons.contains(x))
            && on_together(m, p)
            && on_together(p, other)
            && (apparent(p, other, key).is_some() || horn_and_interact(p, other, key))
    })
}

fn conflicts_of(bindings: &[Binding]) -> Vec<Conflict> {
    // By the key as it reaches the mapper (Esc of the game and of the menus
    // differ; a routed key: by its aliases, the unrouted bindings on all).
    register_routes(bindings);
    let mut by_key: HashMap<u32, Vec<&Binding>> = HashMap::new();
    for b in bindings {
        for &k in &b.keys {
            for p in slot_params(b, k, true) {
                by_key.entry(p).or_default().push(b);
            }
        }
    }
    let mut out = Vec::new();
    let mut keys: Vec<u32> = by_key.keys().copied().collect();
    keys.sort_unstable();
    for k in keys {
        let list = &by_key[&k];
        for (i, a) in list.iter().enumerate() {
            for b in &list[i + 1..] {
                // Esc of the game: every binding there opens the pause.
                let physical = if k == KEY_ESC_GAME { KEY_ESCAPE } else { alias_key(k).unwrap_or(k) };
                if k == KEY_ESC_GAME
                    || a.action_hash == b.action_hash
                    || apparent(a, b, physical).is_some()
                    || horn_and_interact(a, b, physical)
                    || mirror_follows_partner(list, a, b, physical)
                    || mirror_follows_partner(list, b, a, physical)
                {
                    continue;
                }
                out.push(Conflict {
                    key: key_name(k),
                    first: a.id.clone(),
                    second: b.id.clone(),
                    group: a.group.clone(),
                });
            }
        }
    }
    out
}

/// Real conflicts: keys on two bindings of different actions and pad
/// buttons that a context of the title has together, with none of the
/// reasons of [`apparent`].
pub fn conflicts() -> Vec<Conflict> {
    conflicts_of(&table().bindings)
}

/// Writes the user's file (only what differs; `.new` then renamed).
pub fn save() -> Result<PathBuf, String> {
    let t = table();
    let path = t.path.clone().ok_or("no place for keymappings.xml")?;
    let text = render_user(&t.bindings);
    drop(t);
    let tmp = path.with_extension("xml.new");
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))?;
    tracing::info!(path = %path.display(), "keymap: user key mappings written (only what differs)");
    Ok(path)
}

/// Asks for the title's compile of its control data (in the mapper's next
/// update), which puts the keys in use into the mapper. `false`: the
/// keymap is not live (nothing to do).
pub fn apply() -> bool {
    if !*ON {
        return false;
    }
    let changed = {
        let t = table();
        let before = IN_MAPPER.lock().unwrap_or_else(|e| e.into_inner());
        changed_since(&before, &t.bindings)
    };
    QUEUED_CHANGES.store(u32::try_from(changed).unwrap_or(u32::MAX), Ordering::Relaxed);
    let again = RECOMPILE.swap(true, Ordering::AcqRel);
    tracing::info!(
        changed,
        already_queued = again,
        "keymap: apply queued: {changed} bindings differ from what the mapper has; compiled at the start of the mapper's next update, under its lock, before the title's update rebuilds the action bindings"
    );
    true
}

// ---------------------------------------------------------------------------
// What `crate::menumappings` puts in the resolver.
// ---------------------------------------------------------------------------

/// One slot of ours: its named source and compiled source, the parameter
/// and the flags.
pub(crate) struct Slot {
    pub named: u32,
    pub source: u32,
    pub param: u32,
    pub flags: u8,
}

/// What goes in: the slots (named + compiled sources) and the mappings.
pub(crate) struct Plan {
    pub slots: Vec<Slot>,
    /// `{action, sequence, source}`, with the binding's index.
    pub mappings: Vec<(u32, u32, u32, usize)>,
    /// Per group: slots with a key, a sample.
    pub groups: Vec<(String, usize, String)>,
    pub with_key: usize,
    pub stick_flags_from_title: usize,
    pub esc_game: usize,
    /// The sign check of the sticks: `binding: pad flags -> key flags -> value`.
    pub stick_check: Vec<String>,
    /// Rows of the pad mirror (origin `mirror`) left out: no pad pair in the active resolver.
    pub mirror_without_pad: usize,
}

pub(crate) fn named_key(id: &str, slot: usize) -> u32 {
    joaat(&format!("larp_kn_{id}_{slot}"))
}
pub(crate) fn source_key(id: &str, slot: usize) -> u32 {
    joaat(&format!("larp_ks_{id}_{slot}"))
}

/// The flags that make a key (value 1) give what the stick gives at `dir`
/// with the pad mapping's flags `pad` (`0xee9030`: bit 0 inverts, then
/// without bit 1 `max(0, v)`).
fn key_flags(pad: u8, dir: Dir) -> u8 {
    let v = dir.stick_value();
    let v = if pad & 1 != 0 { -v } else { v };
    let v = if pad & 2 != 0 { v } else { v.max(0) };
    match v {
        1 => 0,
        -1 => 3,
        // A key that must give 0 (this way does not move the action now).
        _ => 1,
    }
}

/// The parameter a slot's key goes in as.
fn slot_param(b: &Binding, key: Option<u32>, mouse: bool) -> u32 {
    match key {
        None => INVALID_SOURCE,
        Some(k) if (MOUSE_FIRST..MOUSE_END).contains(&k) && !mouse => INVALID_SOURCE,
        Some(KEY_ESCAPE) if PAUSE_ACTIONS.contains(&b.action_hash) || b.pad == "PAD_START" => KEY_ESC_GAME,
        Some(k) => routed_param(b, k).unwrap_or(k),
    }
}

/// The alias of a binding's key routed by prompt (only that action is on it).
fn prompt_param(b: &Binding, key: u32) -> Option<u32> {
    match &b.prompt_route {
        Some((k, _)) if *k == key => alias_for(key, &prompt_route_of(b.action_hash)),
        _ => None,
    }
}

/// Every parameter a binding's key reaches the mapper as: its own (the
/// alias if routed) and, for an unrouted key that other bindings route,
/// each alias of that key (the key is live there too).
fn slot_params(b: &Binding, key: Option<u32>, mouse: bool) -> Vec<u32> {
    let p = slot_param(b, key, mouse);
    if p == INVALID_SOURCE {
        return Vec::new();
    }
    let mut out = vec![p];
    // The shared context aliases only: a prompt route's alias is its action's
    // alone, and so is a state route's (it replaces the right button's prompt
    // route, only the aims armed, only the interaction unarmed) and an
    // exclusive (`=`) context route's. A binding whose state route names its
    // other key is unrouted on this one.
    let unrouted = b.route.as_ref().is_none_or(|r| key.is_some_and(|k| !r.applies_to(k)));
    if unrouted && p < 0x100 {
        out.extend(
            aliases_of_key(p)
                .into_iter()
                .filter(|(_, r)| r.prompt.is_none() && r.state.is_none() && !r.exclusive)
                .map(|(a, _)| a),
        );
    }
    out
}

/// The slots and mappings for a resolver: `sequences(action)` are the
/// sequences of the title's own mappings of the action (none: `NONZERO`),
/// `stick(action, axis)` the flags of its active pad mapping on that stick.
pub(crate) fn plan(sequences: &dyn Fn(u32) -> Vec<u32>, stick: &dyn Fn(u32, u32) -> Option<u8>) -> Plan {
    let mouse = crate::input_gates::gates().kbm_mouse;
    let mut t = table();
    register_routes(&t.bindings);
    note_in_mapper(&t.bindings);
    let mut plan = Plan {
        slots: Vec::new(),
        mappings: Vec::new(),
        groups: Vec::new(),
        with_key: 0,
        stick_flags_from_title: 0,
        esc_game: 0,
        stick_check: Vec::new(),
        mirror_without_pad: 0,
    };
    let mut groups: Vec<(String, usize, Vec<String>)> = Vec::new();
    let mut seq_cache: HashMap<u32, Vec<u32>> = HashMap::new();
    for i in 0..t.bindings.len() {
        if t.bindings[i].keys.iter().any(Option::is_some) {
            t.mapped[i] = true;
        }
        if !t.mapped[i] {
            continue;
        }
        let b = &t.bindings[i];
        let flags = if b.dir == Dir::Button {
            0
        } else {
            let pad = stick(b.action_hash, b.axis);
            if pad.is_some() {
                plan.stick_flags_from_title += 1;
            }
            let f = pad.unwrap_or(b.default_flags);
            let g = key_flags(f, b.dir);
            if matches!(b.id.as_str(), "INPUT_MOVE_UD:UP" | "INPUT_MOVE_UD:DOWN" | "INPUT_MOVE_LR:RIGHT" | "INPUT_MOVE_UP_ONLY" | "INPUT_FRONTEND_NAV_DOWN") {
                let v = if g & 1 != 0 { -1 } else { 1 };
                let v = if g & 2 != 0 { v } else { v.max(0) };
                plan.stick_check.push(format!(
                    "{}={}: pad flags {f} ({}) -> key flags {g} -> {v:+}",
                    b.id,
                    b.keys[0].map_or_else(|| "-".to_owned(), key_name),
                    if pad.is_some() { "the title's active mapping" } else { "table default" }
                ));
            }
            g
        };
        let mut seqs = seq_cache
            .entry(b.action_hash)
            .or_insert_with(|| {
                let mut s = sequences(b.action_hash);
                s.dedup();
                s
            })
            .clone();
        if seqs.is_empty() {
            // The pad mirror (origin "mirror"): the key only counts with the action's
            // pad pair in the ACTIVE resolver. Without it (the pad only in an option set that is
            // off: 0x744AEDD7 in a test run, M zoomed the camera) the row gets no mapping: no NONZERO
            // stand-in.
            if b.origin == "mirror" {
                plan.mirror_without_pad += 1;
                continue;
            }
            seqs.push(SEQ_DIRECT);
        }
        for slot in 0..2 {
            let params = slot_params(b, b.keys[slot], mouse);
            let param = params.first().copied().unwrap_or(INVALID_SOURCE);
            if param != INVALID_SOURCE {
                plan.with_key += 1;
                if param == KEY_ESC_GAME {
                    plan.esc_game += 1;
                }
                match groups.iter_mut().find(|g| g.0 == b.group) {
                    Some(g) => {
                        g.1 += 1;
                        if g.2.len() < 4 {
                            g.2.push(format!("{}={}", b.id, key_name(param)));
                        }
                    }
                    None => groups.push((b.group.clone(), 1, vec![format!("{}={}", b.id, key_name(param))])),
                }
            }
            // A slot without a key gets no mapping: an INVALID_SOURCE
            // binding is never updated by the mapper, so it stayed "live,
            // state 4" when the action's other bindings went off with their
            // context (measured in a test run: `INPUT_ENTER [2] none state=4` while
            // the pad's and E's were `not live, state 0`), and the title's
            // checks of an action's first binding (`0x50c3c0`: not live and
            // state < 4 = the action is off) could be given it. A rebind
            // compiles again (`apply`), so the slot comes back with its key.
            if param == INVALID_SOURCE {
                continue;
            }
            // The slot's own parameter, then (an unrouted key that other
            // bindings route) one more named source per alias of the key.
            for (n, &param) in params.iter().enumerate() {
                let (named, source) = if n == 0 {
                    (named_key(&b.id, slot), source_key(&b.id, slot))
                } else {
                    (
                        joaat(&format!("larp_kn_{}_{slot}_{param:x}", b.id)),
                        joaat(&format!("larp_ks_{}_{slot}_{param:x}", b.id)),
                    )
                };
                plan.slots.push(Slot {
                    named,
                    source,
                    param,
                    flags,
                });
                for &seq in &seqs {
                    plan.mappings.push((b.action_hash, seq, source, i));
                }
            }
        }
    }
    plan.groups = groups.into_iter().map(|(g, n, s)| (g, n, s.join(","))).collect();
    plan
}

/// The binding's id for a mapping's index (logs).
pub(crate) fn id_of(index: usize) -> String {
    table().bindings.get(index).map_or_else(String::new, |b| b.id.clone())
}

/// The bindings a key (as it reaches the mapper) is in, by id.
pub(crate) fn bindings_on(param: u32) -> Vec<String> {
    let mouse = crate::input_gates::gates().kbm_mouse;
    table()
        .bindings
        .iter()
        .filter(|b| b.keys.iter().any(|&k| k.is_some() && slot_params(b, k, mouse).contains(&param)))
        .map(|b| b.id.clone())
        .collect()
}

/// Some binding has this key (as it reaches the mapper).
pub(crate) fn has_binding(param: u32) -> bool {
    let mouse = crate::input_gates::gates().kbm_mouse;
    table().bindings.iter().any(|b| b.keys.iter().any(|&k| k.is_some() && slot_params(b, k, mouse).contains(&param)))
}

/// Bumped when the keys in use change (`set_key`, `reset`, `reset_all`):
/// who caches what the table says (the Esc actions of `crate::contextprobe`)
/// reads it again.
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(crate) fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

fn bump() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// The actions Esc is a "back" of (rule R2, `crate::inputrules::esc_route`):
/// a binding with `KEY_ESCAPE` that does not reach the mapper as the
/// pause's 0xE8. From the keys in use, so a rebind follows.
pub(crate) fn esc_cancel_actions() -> Vec<u32> {
    esc_cancel_actions_of(&table().bindings)
}

fn esc_cancel_actions_of(bindings: &[Binding]) -> Vec<u32> {
    let mut out: Vec<u32> = bindings
        .iter()
        .filter(|b| b.keys.iter().any(|&k| k == Some(KEY_ESCAPE) && slot_param(b, k, true) == KEY_ESCAPE))
        .map(|b| b.action_hash)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// The ids in the table (each once), for checks.
#[allow(dead_code)]
pub(crate) fn ids() -> HashSet<String> {
    table().bindings.iter().map(|b| b.id.clone()).collect()
}

/// Converts a Windows virtual key or rebind mouse code (`0x01..0x06`,
/// `0xFE`/`0xFF` for wheel) to an engine key source parameter (`KEY_*` or
/// `MOUSE_*`). Returns `None` for Esc (`0x1B`) and F10 (`0x79`).
pub fn vk_to_key(vk: u8) -> Option<u32> {
    match vk {
        0x01 => Some(MOUSE_FIRST),
        0x02 => Some(MOUSE_FIRST + 1),
        0x04 => Some(MOUSE_FIRST + 2),
        0x05 => Some(MOUSE_FIRST + 3),
        0x06 => Some(MOUSE_FIRST + 4),
        0xFE => Some(MOUSE_FIRST + 8),
        0xFF => Some(MOUSE_FIRST + 9),
        0x1B | 0x79 => None,
        0x10 => Some(0xA0),
        0x11 => Some(0xA2),
        0x12 => Some(0xA4),
        other => {
            let p = u32::from(other);
            (p < 0x100 && p != KEY_ESC_GAME && !is_alias(p) && inputnames::first_name(p).is_some()).then_some(p)
        }
    }
}

/// Short human-friendly label for an engine key parameter (`LMB`, `Space`, `W`).
pub fn pretty_key(param: u32) -> String {
    match param {
        0x1000 => "LMB".to_owned(),
        0x1001 => "RMB".to_owned(),
        0x1002 => "MMB".to_owned(),
        0x1003 => "Mouse 4".to_owned(),
        0x1004 => "Mouse 5".to_owned(),
        0x1005 => "Mouse 6".to_owned(),
        0x1006 => "Mouse 7".to_owned(),
        0x1007 => "Mouse 8".to_owned(),
        0x1008 => "Wheel Up".to_owned(),
        0x1009 => "Wheel Dn".to_owned(),
        0x08 => "Back".to_owned(),
        0x09 => "Tab".to_owned(),
        0x0D => "Enter".to_owned(),
        0x13 => "Pause".to_owned(),
        0x14 => "Caps".to_owned(),
        0x1B => "Esc".to_owned(),
        0x20 => "Space".to_owned(),
        0x21 => "PgUp".to_owned(),
        0x22 => "PgDn".to_owned(),
        0x2D => "Ins".to_owned(),
        0x2E => "Del".to_owned(),
        0xA0 => "LShift".to_owned(),
        0xA1 => "RShift".to_owned(),
        0xA2 => "LCtrl".to_owned(),
        0xA3 => "RCtrl".to_owned(),
        0xA4 => "LAlt".to_owned(),
        0xA5 => "RAlt".to_owned(),
        _ => {
            let raw = key_name(param);
            let bare = raw.strip_prefix("KEY_").unwrap_or(&raw);
            if bare.len() == 1 {
                bare.to_owned()
            } else {
                let mut ch = bare.chars();
                match ch.next() {
                    Some(first) => format!("{first}{}", ch.as_str().to_ascii_lowercase()),
                    None => raw,
                }
            }
        }
    }
}

/// Human-readable label for a keymap action id (`INPUT_MELEE_ATTACK` -> `Melee Attack`).
pub fn pretty_action(id: &str) -> String {
    let (base, dir) = match id.split_once(':') {
        Some((b, d)) => (b, Some(d)),
        None => (id, None),
    };
    let stem = base.strip_prefix("INPUT_").unwrap_or(base);
    let words: Vec<String> = stem
        .split('_')
        .filter(|w| !w.is_empty())
        .map(|w| match w {
            "VEH" => "Vehicle".to_owned(),
            "LR" => "L/R".to_owned(),
            "UD" => "U/D".to_owned(),
            "LT" | "RT" | "LB" | "RB" | "HUD" | "SSR" | "GTA" | "FX" | "FPS" => w.to_owned(),
            other => {
                let mut ch = other.chars();
                match ch.next() {
                    Some(first) => format!("{first}{}", ch.as_str().to_ascii_lowercase()),
                    None => String::new(),
                }
            }
        })
        .collect();
    let label = words.join(" ");
    match dir {
        Some(d) => format!("{label} ({})", d.to_ascii_lowercase()),
        None => label,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Esc actions of the default table (what rule R2 of
    /// `crate::inputrules` gets from this table).
    fn esc_cancel_actions_of_default() -> Vec<u32> {
        esc_cancel_actions_of(&parse_default(DEFAULT_TSV).0)
    }

    /// Esc by prompt: the help's `INPUT_GAME_MENU_CANCEL` is an Esc "back"
    /// of the default table, and the most recent sign within the window wins.
    #[test]
    fn esc_by_prompt_takes_the_latest_back_the_title_showed() {
        let cancel = joaat("INPUT_GAME_MENU_CANCEL");
        let quit = joaat("INPUT_MINIGAME_QUIT");
        assert!(esc_cancel_actions_of_default().contains(&cancel));
        let window = PROMPT_WINDOW_US;
        let now = 10_000_000;
        // Nothing shown: the pause.
        assert_eq!(esc_back_latest(&[], now, window), None);
        // Shown longer ago than the window: the pause.
        let old = [(cancel, [now - window - 1, 0, 0])];
        assert_eq!(esc_back_latest(&old, now, window), None);
        // The prompt built 120 ms ago and the binding read 30 ms ago: the read.
        let seen = [(cancel, [now - 120_000, 0, now - 30_000])];
        assert_eq!(esc_back_latest(&seen, now, window), Some((cancel, EscSeen::Read, 30_000)));
        // Two actions: the more recent one.
        let two = [(cancel, [now - 200_000, 0, 0]), (quit, [0, now - 50_000, 0])];
        assert_eq!(esc_back_latest(&two, now, window), Some((quit, EscSeen::Icon, 50_000)));
    }

    /// With `LARP_NATIVE_KEYMAP` off (unset in the tests, as on main) the keys
    /// never go to the mapper by action and the virtual pad keeps its keyboard
    /// binds (`gameinput::mouse::mnk_pad` as before).
    #[test]
    fn the_pad_keeps_its_keys_with_the_keymap_off() {
        assert!(!live());
        assert!(!pad_keys_off());
    }

    #[test]
    fn esc_actions_of_the_table_are_not_the_pause() {
        let esc = esc_cancel_actions_of_default();
        assert!(esc.contains(&joaat("INPUT_GAME_MENU_CANCEL")));
        assert!(esc.contains(&joaat("INPUT_FRONTEND_CANCEL")));
        assert!(!esc.contains(&joaat("INPUT_FRONTEND_PAUSE")));
        assert!(!esc.contains(&joaat("INPUT_FRONTEND_PAUSE_ALTERNATE")));
    }

    /// The rules' tests (`crate::inputrules`) use a copy of these actions:
    /// the copy is the table's.
    #[test]
    fn esc_actions_of_the_table_are_the_rules_fixture() {
        let mut fixture = crate::inputrules::tests::ESC_CANCEL_ACTIONS.to_vec();
        fixture.sort_unstable();
        assert_eq!(esc_cancel_actions_of_default(), fixture);
    }

    /// The default table has no real conflict by the runtime rule.
    #[test]
    fn default_table_has_no_real_conflict() {
        let (bindings, _) = parse_default(DEFAULT_TSV);
        let real = conflicts_of(&bindings);
        assert!(
            real.is_empty(),
            "real conflicts in the default table: {:?}",
            real.iter().map(|c| format!("{} {} x {}", c.key, c.first, c.second)).collect::<Vec<_>>()
        );
    }

    /// INPUT_VEH_TRANSITION (pad X only) drew its prompt in a mission with no
    /// key behind it (play log of 2026-12-10): it has R, as X's other actions.
    #[test]
    fn vehicle_transition_has_the_x_key() {
        let (bindings, _) = parse_default(DEFAULT_TSV);
        let b = bindings.iter().find(|b| b.id == "INPUT_VEH_TRANSITION").expect("row");
        assert_eq!(b.keys[0], parse_key("KEY_R"));
        assert_eq!(b.origin, "mirror");
    }

    /// A mirror key beside a key of another pad button is no conflict only when
    /// a non-mirror action of the mirror's button already shares that key there.
    #[test]
    fn mirror_follows_its_partner_only() {
        let (bindings, _) = parse_default(DEFAULT_TSV);
        let by = |id: &str| bindings.iter().find(|b| b.id == id).expect(id);
        let (vt, sell) = (by("INPUT_VEH_TRANSITION"), by("INPUT_SHOP_SELL"));
        let r = parse_key("KEY_R").unwrap();
        let on_r: Vec<&Binding> = bindings.iter().filter(|b| b.keys.contains(&Some(r))).collect();
        assert!(apparent(vt, sell, r).is_none(), "the pair alone is a clash");
        assert!(mirror_follows_partner(&on_r, vt, sell, r), "X's own R actions already sit beside SHOP_SELL's R");
        assert!(!mirror_follows_partner(&[vt, sell], vt, sell, r), "no partner, no pass");
        assert!(!mirror_follows_partner(&on_r, sell, vt, r), "only a mirror follows");
    }

    /// `apply`'s count: the bindings whose keys differ from what went into
    /// the mapper (one key changed = 1; "restore all" = every changed one).
    #[test]
    fn changed_since_counts_bindings_with_other_keys() {
        let (mut bindings, _) = parse_default(DEFAULT_TSV);
        let before: HashMap<String, [Option<u32>; 2]> = bindings.iter().map(|b| (b.id.clone(), b.keys)).collect();
        assert_eq!(changed_since(&before, &bindings), 0);
        let one = if bindings[0].keys[0] == Some(0x55) { Some(0x56) } else { Some(0x55) };
        bindings[0].keys[0] = one;
        assert_eq!(changed_since(&before, &bindings), 1);
        bindings[1].keys = [None, None];
        let expected = 1 + usize::from(before[&bindings[1].id] != [None, None]);
        assert_eq!(changed_since(&before, &bindings), expected);
        // Back to what the mapper has: nothing to apply.
        for b in &mut bindings {
            b.keys = before[&b.id];
        }
        assert_eq!(changed_since(&before, &bindings), 0);
        // Nothing went in yet: every binding with a key counts.
        let with_key = bindings.iter().filter(|b| b.keys.iter().any(Option::is_some)).count();
        assert_eq!(changed_since(&HashMap::new(), &bindings), with_key);
    }

    /// The pad mirror (origin `mirror`) only goes in with the action's pad pair
    /// in the active resolver: with no pairs its rows get no mapping (no NONZERO
    /// stand-in, the 0x744AEDD7 case of a test run); with a pair they go in.
    #[test]
    fn mirror_rows_need_the_pad_pair() {
        let mirrored = |t: &Table| -> Vec<u32> {
            t.bindings
                .iter()
                .filter(|b| b.origin == "mirror" && b.keys.iter().any(Option::is_some))
                .map(|b| b.action_hash)
                .collect()
        };
        let without = plan(&|_| Vec::new(), &|_, _| None);
        let ours = mirrored(&table());
        assert!(!ours.is_empty(), "the default table has mirror rows");
        assert_eq!(without.mirror_without_pad, ours.len());
        let other_rows = |h: u32| table().bindings.iter().any(|b| b.action_hash == h && b.origin != "mirror");
        for m in &without.mappings {
            assert!(!ours.contains(&m.0) || other_rows(m.0), "mirror action {:#x} mapped without a pad pair", m.0);
        }
        let with = plan(&|_| vec![SEQ_DIRECT], &|_, _| None);
        assert_eq!(with.mirror_without_pad, 0);
        // (mouse keys go in only with LARP_NATIVE_KBM_MOUSE: count the keyboard ones)
        assert!(with.mappings.iter().filter(|m| ours.contains(&m.0)).count() > 0);
    }

    /// The 13th column (`rotulo`): the label of an action without a name and
    /// without a prompt text; empty for a named one.
    #[test]
    fn label_column_is_read() {
        let row = "InVehicle\t0x16C4FD80\t\t\t-\tPAD_R2\tInVehicle\t\t0\t\t\t\tRT action in the driver's seat\n";
        let (bindings, bad) = parse_default(row);
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(bindings[0].label, "RT action in the driver's seat");
        let (table, bad) = parse_default(DEFAULT_TSV);
        assert!(bad.is_empty(), "{bad:?}");
        let named = table.iter().find(|b| b.id == "INPUT_JUMP").expect("INPUT_JUMP");
        assert!(named.label.is_empty());
    }

    const KEY_Q: u32 = 0x51;
    const KEY_F: u32 = 0x46;
    const IN_VEHICLE: u32 = 0x579f_fac8;
    const ON_FOOT: u32 = 0xf5a6_38b9;

    /// Routes by context: Q of the car's radio reaches the mapper as
    /// one alias in a vehicle, the cover's Q as another one elsewhere; an
    /// unrouted Q binding is on both; a key without routes stays itself.
    #[test]
    fn route_chosen_by_context() {
        let (bindings, bad) = parse_default(DEFAULT_TSV);
        assert!(bad.is_empty(), "{bad:?}");
        register_routes(&bindings);
        let find = |id: &str| bindings.iter().find(|b| b.id == id).unwrap_or_else(|| panic!("{id} in the table"));
        let radio = find("INPUT_VEH_OPEN_VEHICLE_MENU");
        let cover = find("INPUT_COVER");
        assert_eq!(radio.route.as_ref().map(Route::text).as_deref(), Some("579FFAC8"));
        assert_eq!(cover.route.as_ref().map(Route::text).as_deref(), Some("!579FFAC8"));
        let in_car = slot_param(radio, Some(KEY_Q), true);
        let on_foot = slot_param(cover, Some(KEY_Q), true);
        assert!(is_alias(in_car), "{in_car:#x}");
        assert!(is_alias(on_foot), "{on_foot:#x}");
        assert_ne!(in_car, on_foot);
        assert_eq!(route_param(KEY_Q, &[IN_VEHICLE], &[]), in_car);
        assert_eq!(route_param(KEY_Q, &[ON_FOOT], &[]), on_foot);
        assert_eq!(route_param(KEY_Q, &[], &[]), on_foot, "contexts not known: not in a vehicle");
        assert_eq!(route_param(KEY_F, &[IN_VEHICLE], &[]), KEY_F);
        // The character wheel (Alt) is on in the car: Q switches, as on foot.
        let switch = find("INPUT_SWITCH_CHARACTER");
        assert_eq!(switch.route.as_ref().map(Route::text).as_deref(), Some("!579FFAC8"));
        assert_eq!(slot_param(switch, Some(KEY_Q), true), on_foot);
        assert_eq!(route_param(KEY_Q, &[IN_VEHICLE, SCRIPT_WHEEL_CONTEXT], &[]), on_foot);
        assert_eq!(route_param(KEY_Q, &[ON_FOOT, SCRIPT_WHEEL_CONTEXT], &[]), on_foot);
        // An unrouted binding of Q (the parachute's brake) is on the key and both aliases.
        if let Some(brake) = bindings.iter().find(|b| b.route.is_none() && b.keys.contains(&Some(KEY_Q))) {
            let params = slot_params(brake, Some(KEY_Q), true);
            assert!(params.contains(&KEY_Q) && params.contains(&in_car) && params.contains(&on_foot), "{}: {params:x?}", brake.id);
        }
        assert_eq!(alias_key(in_car), Some(KEY_Q));
    }

    /// The release goes where the press went, whatever the contexts then.
    #[test]
    fn release_goes_where_the_press_went() {
        let (bindings, _) = parse_default(DEFAULT_TSV);
        register_routes(&bindings);
        let memory = RouteMemory::new();
        let in_car = memory.param(KEY_Q, true, &[IN_VEHICLE], &[]);
        assert_ne!(in_car, KEY_Q);
        assert_eq!(memory.param(KEY_Q, false, &[ON_FOOT], &[]), in_car, "out of the car with Q held");
        let on_foot = memory.param(KEY_Q, true, &[ON_FOOT], &[]);
        assert_ne!(on_foot, in_car);
        assert_eq!(memory.param(KEY_Q, false, &[IN_VEHICLE], &[]), on_foot, "into the car with Q held");
        assert_eq!(memory.param(KEY_Q, false, &[IN_VEHICLE], &[]), KEY_Q, "a release with no press kept: the key");
        assert_eq!(memory.param(KEY_F, true, &[IN_VEHICLE], &[]), KEY_F);
        assert_eq!(memory.param(KEY_F, false, &[], &[]), KEY_F);
    }

    /// The door's lockpick prompt ("Arrombar") of `0x47496305` and of `0x28CA46BF`.
    const BOOT: u32 = 0x4749_6305;
    const TRUNK_X: u32 = 0x28ca_46bf;

    /// Route by prompt: F goes to the action whose prompt is on
    /// screen; with none, too old, or two, F stays F (entering the vehicle).
    #[test]
    fn route_by_prompt_on_screen() {
        let (bindings, bad) = parse_default(DEFAULT_TSV);
        assert!(bad.is_empty(), "{bad:?}");
        register_routes(&bindings);
        let find = |id: &str| bindings.iter().find(|b| b.id == id).unwrap_or_else(|| panic!("{id} in the table"));
        let boot = find("0x47496305");
        assert_eq!(boot.prompt_route.as_ref().map(|(k, m)| (*k, m.as_str())), Some((KEY_F, "BLIP_STYLE_VEHICLE_STAT_ALM_ON")));
        let to_boot = slot_param(boot, Some(KEY_F), true);
        let to_trunk_x = slot_param(find("0x28CA46BF"), Some(KEY_F), true);
        assert!(is_alias(to_boot) && to_boot != to_trunk_x);
        // its other key is not routed
        assert_eq!(slot_param(boot, Some(0x45), true), 0x45);
        assert_eq!(route_param(KEY_F, &[ON_FOOT], &[(BOOT, 40_000)]), to_boot, "the prompt on screen");
        assert_eq!(route_param(KEY_F, &[ON_FOOT], &[(TRUNK_X, 0)]), to_trunk_x);
        assert_eq!(route_param(KEY_F, &[ON_FOOT], &[]), KEY_F, "no prompt: the table's own (enter the vehicle)");
        assert_eq!(route_param(KEY_F, &[ON_FOOT], &[(BOOT, PROMPT_WINDOW_US + 1)]), KEY_F, "a prompt too old");
        assert_eq!(route_param(KEY_F, &[ON_FOOT], &[(BOOT, 10_000), (TRUNK_X, 20_000)]), KEY_F, "two prompts: the table's own");
        assert_eq!(route_param(KEY_F, &[ON_FOOT], &[(0x1234_5678, 0)]), KEY_F, "a prompt of another action");
        // exclusive: entering the vehicle (F, no route) is not on the prompt aliases
        let enter = slot_params(find("INPUT_ENTER"), Some(KEY_F), true);
        assert!(enter == vec![KEY_F], "INPUT_ENTER: {enter:x?}");
    }

    /// The release of a key routed by prompt goes where the press went, the
    /// prompt gone or not.
    #[test]
    fn prompt_route_release_goes_where_the_press_went() {
        let (bindings, _) = parse_default(DEFAULT_TSV);
        register_routes(&bindings);
        let memory = RouteMemory::new();
        let pressed = memory.param(KEY_F, true, &[ON_FOOT], &[(BOOT, 0)]);
        assert_ne!(pressed, KEY_F);
        assert_eq!(memory.param(KEY_F, false, &[ON_FOOT], &[]), pressed, "the prompt went away with F held");
        let plain = memory.param(KEY_F, true, &[ON_FOOT], &[]);
        assert_eq!(plain, KEY_F);
        assert_eq!(memory.param(KEY_F, false, &[ON_FOOT], &[(BOOT, 0)]), KEY_F, "a prompt came up with F held");
    }

    /// A prompt is noted only with the rule's marker in its text.
    #[test]
    fn prompt_noted_only_with_its_marker() {
        let (bindings, _) = parse_default(DEFAULT_TSV);
        register_routes(&bindings);
        assert!(prompt_watched(TRUNK_X));
        assert!(!prompt_watched(0x1234_5678));
        note_prompt(TRUNK_X, "Esvaziar porta-malas");
        assert!(prompts_seen().iter().all(|&(a, _)| a != TRUNK_X), "no marker: not on screen");
        note_prompt(TRUNK_X, "~BLIP_STYLE_VEHICLE_STAT_ALM_ON~~s~  Arrombar");
        assert!(prompts_seen().iter().any(|&(a, ago)| a == TRUNK_X && ago < PROMPT_WINDOW_US));
    }

    /// A rule with a window of its own (`KEY:MARKER@MS`: the jet-ski's
    /// INPUT_VEH_DETACH on O, 750 ms, no marker): its prompt counts for that
    /// long; the other rules keep the common 250 ms. Without its prompt, O
    /// is the trailer's detach (0x5D1BFA76), which is never on the alias.
    #[test]
    fn prompt_rule_window_of_its_own() {
        const KEY_O: u32 = 0x4f;
        const DETACH: u32 = joaat("INPUT_VEH_DETACH");
        let (bindings, bad) = parse_default(DEFAULT_TSV);
        assert!(bad.is_empty(), "{bad:?}");
        register_routes(&bindings);
        let find = |id: &str| bindings.iter().find(|b| b.id == id).unwrap_or_else(|| panic!("{id} in the table"));
        let detach = find("INPUT_VEH_DETACH");
        assert_eq!(detach.prompt_route.as_ref().map(|(k, m)| (*k, m.as_str())), Some((KEY_O, "@750")));
        assert_eq!(prompt_window(DETACH), 750_000);
        assert_eq!(prompt_window(BOOT), PROMPT_WINDOW_US, "the other rules keep the common window");
        let to_detach = slot_param(detach, Some(KEY_O), true);
        assert!(is_alias(to_detach), "{to_detach:#x}");
        assert_eq!(route_param(KEY_O, &[IN_VEHICLE], &[(DETACH, 600_000)]), to_detach, "600 ms: still on screen for this rule");
        assert_eq!(route_param(KEY_O, &[IN_VEHICLE], &[(DETACH, 750_001)]), KEY_O, "past its window: the trailer's detach");
        assert_eq!(route_param(KEY_O, &[IN_VEHICLE], &[]), KEY_O, "no prompt: the trailer's detach");
        assert_eq!(route_param(KEY_F, &[ON_FOOT], &[(BOOT, 300_000)]), KEY_F, "300 ms is past the common window");
        assert_eq!(slot_params(find("0x5D1BFA76"), Some(KEY_O), true), vec![KEY_O], "the trailer's detach is not on the alias");
    }

    /// The state route's grammar (column 15 `[KEY:][!]state:NAME[;contexts]`):
    /// the key it names, its bit, its contexts; malformed text is no route.
    #[test]
    fn state_route_parses_and_holds() {
        use crate::input_state::{ARMED, PLAY};
        const MOUSE_RIGHT: u32 = 0x1001;
        const KEY_UP: u32 = 0x26;
        let r = Route::parse("MOUSE_RIGHT:!state:armed;579FFAC8").expect("a state route");
        assert_eq!(r.state, Some(StateRoute { name: "armed", bit: ARMED, not: true, key: Some(MOUSE_RIGHT) }));
        assert_eq!((r.not, r.contexts.as_slice(), r.prompt), (false, &[IN_VEHICLE][..], None));
        assert_eq!(Route::parse(&r.text()).as_ref(), Some(&r), "{}", r.text());
        assert!(r.applies_to(MOUSE_RIGHT) && !r.applies_to(KEY_UP));
        assert!(r.holds_state(&[IN_VEHICLE], PLAY));
        assert!(!r.holds_state(&[IN_VEHICLE], PLAY | ARMED));
        assert!(!r.holds_state(&[ON_FOOT], PLAY), "its context off");
        assert!(!r.holds_state(&[], 0), "contexts not known: not in a vehicle");
        let plain = Route::parse("state:armed").expect("no key, no contexts");
        assert_eq!(plain.state.map(|s| (s.key, s.not)), Some((None, false)));
        assert!(plain.contexts.is_empty() && plain.applies_to(KEY_UP) && plain.applies_to(MOUSE_RIGHT));
        assert!(plain.holds_state(&[], ARMED) && !plain.holds_state(&[IN_VEHICLE], PLAY));
        assert_eq!(plain.text(), "state:armed");
        let off_car = Route::parse("state:armed;!579FFAC8").expect("negated contexts");
        assert!(off_car.holds_state(&[ON_FOOT], ARMED) && !off_car.holds_state(&[IN_VEHICLE], ARMED));
        for bad in ["state:", "state:nadando", "!state:xyz", "KEY_XYZZY:state:armed", "MOUSE_RIGHT!state:armed", "state:armed;", "state:armed;zz"] {
            assert_eq!(Route::parse(bad), None, "{bad}");
        }
        // A context route has no state part: it never holds as one, it is for every key.
        let ctx = Route::parse("579FFAC8").expect("a context route");
        assert!(ctx.state.is_none() && !ctx.holds_state(&[IN_VEHICLE], ARMED) && ctx.applies_to(KEY_UP));
    }

    /// The right button by the player's state (a test run proved `armed`
    /// at the weapon wheel's choice in the car): in the car armed it aims
    /// (`VEH_AIM`, `VEH_CAR_AIM`, `VEH_PASSENGER_AIM`, `VEH_BOAT_AIM` on one
    /// exclusive alias), even with a person's prompt on screen; unarmed it
    /// interacts (`INTERACT_LOCKON_VEH` alone on another); out of the car the
    /// button is itself; the up arrow interacts armed or not.
    #[test]
    fn right_button_routed_by_the_player_state() {
        use crate::input_state::{ARMED, DRIVEBY, HELD, PLAY};
        const MOUSE_RIGHT: u32 = 0x1001;
        const KEY_UP: u32 = 0x26;
        const LOCKON_VEH: u32 = joaat("INPUT_INTERACT_LOCKON_VEH");
        let (bindings, bad) = parse_default(DEFAULT_TSV);
        assert!(bad.is_empty(), "{bad:?}");
        register_routes(&bindings);
        let find = |id: &str| bindings.iter().find(|b| b.id == id).unwrap_or_else(|| panic!("{id} in the table"));
        let veh = find("INPUT_INTERACT_LOCKON_VEH");
        assert!(veh.prompt_route.is_none(), "the prompt route LBLIP_ is gone");
        assert_eq!(veh.route, Route::parse("MOUSE_RIGHT:!state:armed;579FFAC8"));
        let interact = slot_param(veh, Some(MOUSE_RIGHT), true);
        assert!(is_alias(interact), "{interact:#x}");
        assert_eq!(slot_params(veh, Some(MOUSE_RIGHT), true), vec![interact]);
        assert_eq!(slot_params(veh, Some(KEY_UP), true), vec![KEY_UP], "the up arrow is not routed");
        let aim = slot_param(find("INPUT_VEH_AIM"), Some(MOUSE_RIGHT), true);
        assert!(is_alias(aim) && aim != interact, "{aim:#x}");
        for id in ["INPUT_VEH_AIM", "INPUT_VEH_CAR_AIM", "INPUT_VEH_PASSENGER_AIM", "INPUT_VEH_BOAT_AIM"] {
            assert_eq!(slot_params(find(id), Some(MOUSE_RIGHT), true), vec![aim], "{id}: only on the armed alias");
        }
        // Exclusive: an unrouted binding of the button stays on the button only.
        assert_eq!(slot_params(find("INPUT_AIM"), Some(MOUSE_RIGHT), true), vec![MOUSE_RIGHT]);
        let car = [IN_VEHICLE];
        assert_eq!(route_param_with(MOUSE_RIGHT, &car, &[], PLAY | ARMED), aim);
        assert_eq!(route_param_with(MOUSE_RIGHT, &car, &[], PLAY), interact);
        assert_eq!(route_param_with(MOUSE_RIGHT, &car, &[(LOCKON_VEH, 0)], PLAY | ARMED), aim, "armed always aims");
        assert_eq!(route_param_with(MOUSE_RIGHT, &car, &[(LOCKON_VEH, 0)], PLAY), interact);
        assert_eq!(route_param_with(MOUSE_RIGHT, &car, &[], PLAY | HELD | DRIVEBY), interact, "only `armed` decides");
        assert_eq!(route_param_with(MOUSE_RIGHT, &car, &[], 0), interact, "state not read: unarmed");
        assert_eq!(route_param_with(MOUSE_RIGHT, &[ON_FOOT], &[], PLAY | ARMED), MOUSE_RIGHT, "on foot: the button itself");
        assert_eq!(route_param_with(MOUSE_RIGHT, &[ON_FOOT], &[], PLAY), MOUSE_RIGHT);
        assert_eq!(route_param_with(KEY_UP, &car, &[], PLAY | ARMED), KEY_UP);
        // The script wheel (`Alt`) is on in the car: the button confirms, it goes as itself.
        let wheel = [IN_VEHICLE, SCRIPT_WHEEL_CONTEXT];
        assert_eq!(route_param_with(MOUSE_RIGHT, &wheel, &[], PLAY | ARMED), MOUSE_RIGHT);
        assert_eq!(route_param_with(MOUSE_RIGHT, &wheel, &[], PLAY), MOUSE_RIGHT);
        assert_eq!(route_param_with(MOUSE_RIGHT, &car, &[], PLAY | ARMED), aim, "wheel off: unchanged");
        // The release goes where the press went (the tests' state: not read, unarmed).
        let memory = RouteMemory::new();
        assert_eq!(memory.param(MOUSE_RIGHT, true, &car, &[]), interact);
        assert_eq!(memory.param(MOUSE_RIGHT, false, &[ON_FOOT], &[]), interact, "out of the car with the button held");
        assert_eq!(memory.param(MOUSE_RIGHT, true, &[ON_FOOT], &[]), MOUSE_RIGHT);
        assert_eq!(memory.param(MOUSE_RIGHT, false, &car, &[]), MOUSE_RIGHT, "into the car with it held");
        // The wheel is never routed.
        assert_eq!(memory.param(0x1008, true, &car, &[]), 0x1008);
        assert!(aliases_of_key(MOUSE_RIGHT).iter().all(|(_, r)| r.prompt.is_none()), "no route by prompt left on the button");
        assert!(alias_key(aim) == Some(MOUSE_RIGHT) && alias_key(interact) == Some(MOUSE_RIGHT));
    }

    /// An exclusive context route (`=`): in the claw machine the up arrow
    /// raises the arm only. Its alias carries no unrouted binding of the key
    /// (the vehicle interaction on the d-pad's up, on beside the machine's
    /// contexts); outside them the arrow goes as itself, to that interaction.
    #[test]
    fn exclusive_route_keeps_the_key_for_its_action() {
        const KEY_UP: u32 = 0x26;
        const KEY_DOWN: u32 = 0x28;
        let r = Route::parse("=605DC1DF,72FCE379,BFDDA5BB,CB248967,F4CACE1B").expect("an exclusive context route");
        assert!(r.exclusive && !r.not && r.state.is_none() && r.prompt.is_none());
        assert_eq!(r.text(), "=605DC1DF,72FCE379,BFDDA5BB,CB248967,F4CACE1B");
        assert_eq!(Route::parse(&r.text()).as_ref(), Some(&r));
        assert!(!Route::parse("605DC1DF,72FCE379,BFDDA5BB,CB248967,F4CACE1B").expect("a plain route").exclusive);
        assert_eq!(Route::parse("=state:armed"), None, "a state route is exclusive already");
        assert_eq!(Route::parse("="), None);

        let (bindings, bad) = parse_default(DEFAULT_TSV);
        assert!(bad.is_empty(), "{bad:?}");
        register_routes(&bindings);
        let find = |id: &str| bindings.iter().find(|b| b.id == id).unwrap_or_else(|| panic!("{id} in the table"));
        const CLAW_CONTEXT: u32 = 0x605d_c1df;
        for (id, key) in [("0x231477F0:UP", KEY_UP), ("0x231477F0:DOWN", KEY_DOWN)] {
            let arm = find(id);
            assert!(arm.route.as_ref().is_some_and(|r| r.exclusive), "{id}");
            let alias = slot_param(arm, Some(key), true);
            assert!(is_alias(alias), "{id}: {alias:#x}");
            assert_eq!(route_param(key, &[IN_VEHICLE, CLAW_CONTEXT], &[]), alias, "{id} in the machine");
            assert_eq!(route_param(key, &[IN_VEHICLE], &[]), key, "{id} elsewhere");
            assert_eq!(slot_params(arm, Some(key), true), vec![alias]);
            let others: Vec<&Binding> =
                bindings.iter().filter(|b| b.id != id && b.route.is_none() && b.keys.contains(&Some(key))).collect();
            assert!(!others.is_empty(), "{id}: the key has other actions");
            for b in others {
                let params = slot_params(b, Some(key), true);
                assert!(params.contains(&key) && !params.contains(&alias), "{}: {params:x?}", b.id);
            }
        }
        let lock_on = find("INPUT_INTERACT_LOCKON_VEH");
        assert!(!slot_params(lock_on, Some(KEY_UP), true).contains(&slot_param(find("0x231477F0:UP"), Some(KEY_UP), true)));
    }

    /// The routes of column 15 name only contexts of `crate::inputrules`'
    /// table: a route on a context the rules do not know would never hold.
    #[test]
    fn routes_name_known_contexts() {
        let (bindings, bad) = parse_default(DEFAULT_TSV);
        assert!(bad.is_empty(), "{bad:?}");
        assert!(bindings.iter().any(|b| b.route.is_some()), "no route read");
        let unknown: Vec<String> = bindings
            .iter()
            .filter_map(|b| b.route.as_ref().map(|r| (b, r)))
            .flat_map(|(b, r)| r.contexts.iter().map(move |&h| (b, h)))
            .filter(|&(_, h)| crate::inputrules::context(h).is_none())
            .map(|(b, h)| format!("{} {h:08X}", b.id))
            .collect();
        assert!(unknown.is_empty(), "{unknown:?}");
    }

    /// No alias is a key a keyboard sends or the remapping screen offers:
    /// the title's key table names none of them, none is a key Windows
    /// gives a meaning (the ranges kept out, each with why), no row of the
    /// default table uses one, and the nine first are the old 0x97..=0x9F
    /// (the aliases given before keep their value).
    #[test]
    fn aliases_are_no_real_key() {
        // Kept out (learn.microsoft.com "Virtual-Key Codes"):
        let kept_out: [(std::ops::RangeInclusive<u32>, &str); 6] = [
            (0x88..=0x8F, "Reserved (the UI navigation keys of newer SDKs, from the pad)"),
            (0xC1..=0xC2, "Reserved: VK_ABNT_C1/C2 of the Brazilian ABNT2 keyboard"),
            (0xC3..=0xDA, "VK_GAMEPAD_*: the pad's buttons"),
            (0x92..=0x96, "OEM specific (0x92 = KEY_NUMPADEQUALS in the title's table)"),
            (0xE8..=0xE8, "KEY_ESC_GAME: the pause's Esc"),
            (0x00..=0x07, "the mouse's virtual keys and VK_CANCEL"),
        ];
        assert_eq!(ALIAS_CODES[..9], [0x97, 0x98, 0x99, 0x9a, 0x9b, 0x9c, 0x9d, 0x9e, 0x9f]);
        for (i, &p) in ALIAS_CODES.iter().enumerate() {
            assert!(p < 0x100 && p != KEY_ESCAPE && p != KEY_ESC_GAME, "{p:#x}");
            assert!(!ALIAS_CODES[..i].contains(&p), "{p:#x} twice");
            assert!(
                (0x97..=0x9F).contains(&p) || (0x3A..=0x40).contains(&p) || (0x0E..=0x0F).contains(&p),
                "{p:#x}: not in a range Windows leaves unassigned or undefined"
            );
            if let Some((_, why)) = kept_out.iter().find(|(r, _)| r.contains(&p)) {
                panic!("{p:#x} is kept out: {why}");
            }
            assert!(inputnames::first_name(p).is_none(), "{p:#x} has a name in the title's key table");
        }
        assert!(bindable_keys().iter().all(|(p, _)| !is_alias(*p)));
        let (bindings, _) = parse_default(DEFAULT_TSV);
        assert!(
            bindings.iter().all(|b| b.keys.iter().flatten().all(|k| !is_alias(*k))),
            "a key of the table is an alias"
        );
    }

    /// Measured in a test run: with only OnFoot on top, one F gave INPUT_ENTER and
    /// INPUT_MELEE_ATTACK `just_pressed` (the character punched the car): the
    /// pair is measured, and the classic layout's F to enter with the default PC layout's F of the melee
    /// attack is a real conflict again if the table ever puts it back.
    #[test]
    fn enter_and_melee_attack_on_one_key_is_a_real_conflict() {
        let (mut bindings, _) = parse_default(DEFAULT_TSV);
        let enter = bindings.iter().find(|b| b.id == "INPUT_ENTER").expect("INPUT_ENTER");
        let enter_key = enter.keys[0].expect("a key to enter");
        assert!(on_together(enter, bindings.iter().find(|b| b.id == "INPUT_MELEE_ATTACK").expect("INPUT_MELEE_ATTACK")));
        let i = bindings.iter().position(|b| b.id == "INPUT_MELEE_ATTACK").expect("INPUT_MELEE_ATTACK");
        bindings[i].keys = [Some(enter_key), None];
        bindings[i].key_from = [b'r', b'0'];
        let real = conflicts_of(&bindings);
        assert!(
            real.iter().any(|c| [c.first.as_str(), c.second.as_str()] == ["INPUT_ENTER", "INPUT_MELEE_ATTACK"]
                || [c.first.as_str(), c.second.as_str()] == ["INPUT_MELEE_ATTACK", "INPUT_ENTER"]),
            "ENTER x MELEE_ATTACK on {}: {:?}",
            key_name(enter_key),
            real.iter().map(|c| format!("{} {} x {}", c.key, c.first, c.second)).collect::<Vec<_>>()
        );
    }

    /// Aiming's context was measured on top of on foot: the set is in.
    #[test]
    fn precision_aim_with_on_foot_is_measured() {
        assert!(
            measured_sets().iter().any(|s| s.contains(&0x9e5e_209e) && s.contains(&0xf5a6_38b9)),
            "PrecisionAimContext + OnFoot in keymap_contexts.tsv"
        );
    }

    /// The data rows of a table (comments and blank lines left out), split
    /// on tabs.
    fn tsv_rows(text: &str) -> Vec<Vec<&str>> {
        text.lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
            .map(|l| l.split('\t').collect())
            .collect()
    }

    fn is_hash(cell: &str) -> bool {
        cell.len() == 8 && cell.bytes().all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
    }

    fn hash_list(cell: &str) -> Vec<&str> {
        cell.split(',').filter(|h| !h.is_empty()).collect()
    }

    const CONTEXT_ACTIONS_TSV: &str = include_str!("keymap_context_actions.tsv");
    const UI_MENUS_TSV: &str = include_str!("keymap_ui_menu_contexts.tsv");

    /// The tables are in one format, so a hand edit that breaks it fails
    /// here: ASCII, a fixed number of columns, hashes as 8 upper-case hex
    /// digits, hash lists without repeats (and sorted in the tables of this
    /// module), one row per id, each measured pair once and in order.
    #[test]
    fn tables_are_canonical() {
        let tables: [(&str, &str, usize, &[usize], &[usize], bool); 5] = [
            ("keymap_default.tsv", DEFAULT_TSV, 16, &[], &[9, 10], true),
            ("keymap_contexts.tsv", MEASURED_TSV, 1, &[], &[0], true),
            ("keymap_pairs.tsv", PAIRS_TSV, 2, &[0, 1], &[], true),
            // The context tables (`crate::inputrules`): their action lists
            // keep the order of the title's data.
            ("keymap_context_actions.tsv", CONTEXT_ACTIONS_TSV, 5, &[0, 2], &[4], false),
            ("keymap_ui_menu_contexts.tsv", UI_MENUS_TSV, 3, &[0], &[], false),
        ];
        for (name, text, columns, hashes, lists, sorted) in tables {
            assert!(text.is_ascii(), "{name}: not ASCII");
            for row in tsv_rows(text) {
                assert_eq!(row.len(), columns, "{name}: {row:?}");
                for &c in hashes {
                    assert!(is_hash(row[c]), "{name}: column {}: {:?}", c + 1, row[c]);
                }
                for &c in lists {
                    let list = hash_list(row[c]);
                    assert!(list.iter().all(|h| is_hash(h)), "{name}: column {}: {:?}", c + 1, row[c]);
                    let unique: HashSet<&&str> = list.iter().collect();
                    assert_eq!(unique.len(), list.len(), "{name}: repeats in column {}: {:?}", c + 1, row[c]);
                    if sorted {
                        assert!(list.windows(2).all(|w| w[0] < w[1]), "{name}: column {} not sorted: {:?}", c + 1, row[c]);
                    }
                }
            }
        }
        let ids: Vec<&str> = tsv_rows(DEFAULT_TSV).iter().map(|r| r[1]).collect();
        let unique: HashSet<&&str> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len(), "an id twice in keymap_default.tsv");
        let pairs: Vec<(&str, &str)> = tsv_rows(PAIRS_TSV).iter().map(|r| (r[0], r[1])).collect();
        assert!(pairs.iter().all(|(a, b)| a < b), "a pair not in order");
        assert!(pairs.windows(2).all(|w| w[0] < w[1]), "pairs not sorted or a pair twice");
    }

    /// Every context a row of the default table names as an action's own
    /// (column 10) is a context of `crate::inputrules`' table: the rules and
    /// the conflict rule read the same contexts.
    #[test]
    fn own_contexts_are_known_contexts() {
        let (bindings, bad) = parse_default(DEFAULT_TSV);
        assert!(bad.is_empty(), "{bad:?}");
        let unknown: Vec<String> = bindings
            .iter()
            .flat_map(|b| b.own_contexts.iter().map(move |&h| (b, h)))
            .filter(|&(_, h)| crate::inputrules::context(h).is_none())
            .map(|(b, h)| format!("{} {h:08X}", b.id))
            .collect();
        assert!(unknown.is_empty(), "{unknown:?}");
    }

    /// Both actions of each measured pair are an own action of some context
    /// of `crate::inputrules`' table (the pairs are measurements of actions
    /// the rules know).
    #[test]
    fn measured_pairs_are_owned_actions() {
        let owned: HashSet<u32> = tsv_rows(CONTEXT_ACTIONS_TSV)
            .iter()
            .flat_map(|r| hash_list(r[4]))
            .filter_map(|h| u32::from_str_radix(h, 16).ok())
            .collect();
        let stray: Vec<String> = measured_pairs()
            .iter()
            .flat_map(|&(a, b)| [a, b])
            .filter(|h| !owned.contains(h))
            .map(|h| format!("{h:08X}"))
            .collect();
        assert!(stray.is_empty(), "{stray:?}");
    }

    /// The measured sets name only contexts of the context table (it holds
    /// every context of the title's control data). A new one outside it
    /// must be explained here.
    #[test]
    fn measured_sets_without_own_actions_are_inert() {
        let outside: Vec<u32> = {
            let mut v: Vec<u32> = measured_sets()
                .iter()
                .flatten()
                .copied()
                .filter(|&h| crate::inputrules::context(h).is_none())
                .collect();
            v.sort_unstable();
            v.dedup();
            v
        };
        assert_eq!(outside, Vec::<u32>::new(), "contexts of keymap_contexts.tsv outside keymap_context_actions.tsv");
    }

    #[test]
    fn vk_and_pretty_helpers_map_mouse_and_keyboard() {
        assert_eq!(vk_to_key(0x01), Some(0x1000));
        assert_eq!(vk_to_key(0x02), Some(0x1001));
        assert_eq!(vk_to_key(0xFE), Some(0x1008));
        assert_eq!(vk_to_key(0xFF), Some(0x1009));
        assert_eq!(vk_to_key(0x1B), None);
        assert_eq!(vk_to_key(0x79), None);
        assert_eq!(vk_to_key(b'R'), Some(u32::from(b'R')));
        assert_eq!(pretty_key(0x1000), "LMB");
        assert_eq!(pretty_key(0x1001), "RMB");
        assert_eq!(pretty_key(0x20), "Space");
        assert_eq!(pretty_action("INPUT_MELEE_ATTACK"), "Melee Attack");
        assert_eq!(pretty_action("INPUT_VEH_EXIT"), "Vehicle Exit");
        assert_eq!(pretty_action("INPUT_SNIPER_ZOOM:UP"), "Sniper Zoom (up)");
    }

    #[test]
    fn map_wasd_pans_without_rotating() {
        let (bindings, bad) = parse_default(DEFAULT_TSV);
        assert!(bad.is_empty(), "{bad:?}");
        let by = |id: &str| bindings.iter().find(|b| b.id == id).expect(id);
        for (id, key) in [
            ("INPUT_FRONTEND_MAP_MOVE_LR:LEFT", "KEY_A"),
            ("INPUT_FRONTEND_MAP_MOVE_LR:RIGHT", "KEY_D"),
            ("INPUT_FRONTEND_MAP_MOVE_UD:DOWN", "KEY_S"),
            ("INPUT_FRONTEND_MAP_MOVE_UD:UP", "KEY_W"),
        ] {
            assert_eq!(by(id).keys[0], parse_key(key), "{id}");
        }
        let wasd: Vec<Option<u32>> = ["KEY_W", "KEY_A", "KEY_S", "KEY_D"].into_iter().map(parse_key).collect();
        for id in [
            "INPUT_FRONTEND_MAP_ROTATE_LR:LEFT",
            "INPUT_FRONTEND_MAP_ROTATE_LR:RIGHT",
            "INPUT_FRONTEND_MAP_ROTATE_UD:DOWN",
            "INPUT_FRONTEND_MAP_ROTATE_UD:UP",
        ] {
            assert!(by(id).keys.iter().all(|k| !wasd.contains(k)), "{id} must not bind WASD");
        }
    }
}
