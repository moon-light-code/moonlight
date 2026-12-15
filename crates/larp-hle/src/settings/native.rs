//! The layer's options as rows and tabs of the title's own Settings menu.
//!
//! The title fills that menu from its code. A provider object holds the
//! tabs. For the open tab it holds groups, each a subheader with rows, and
//! a row is an object the menu's widgets read and write by member name.
//! Two of the provider's functions are wrapped here:
//! - the one that adds a tab: after Display it also adds Graphics and
//!   Advanced Graphics;
//! - the one that sorts and counts the open tab's rows: it then adds the
//!   rows of the options that belong in that tab, to a group of the title
//!   where there is one (the screen type to Display) and to a new group
//!   otherwise.
//!
//! The F10 menu shows the same options and stays as it is: both write
//! through `menu::change`. The rows are there only with
//! `LARP_NATIVE_SETTINGS=1`.
//!
//! A row of ours is laid out like the title's whole-number row and has the
//! title's stepper as its widget. Its value is the place of the option's
//! choice among those offered. The choice's text is a text key in the row,
//! which `larp_game::settings_row` makes the stepper show, and the title's
//! text lookup is wrapped to answer the keys of our texts.

use std::collections::HashMap;
use std::ffi::{CString, c_char};
use std::mem::offset_of;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, RwLock};
use std::time::{Duration, Instant};

use larp_game::rbf::Doc;
use larp_game::settings::{Page, When};
use larp_game::settings_row;
use larp_loader::callhook::{self, Regs};

use super::menu;
use super::{State, state};
use crate::native_actions::joaat;

const RBF_CALLS: [usize; 2] = [0x0406_5888, 0x016b_31e8];
const RBF_CONSTRUCTOR: usize = 0x016b_3200;
const READ_STREAM: usize = 0x051d_2260;
const DESTROY_READER: usize = 0x0164_2120;
const DESTROY_PROLOGUE: [u8; 6] = [0x56, 0x57, 0x48, 0x83, 0xec, 0x28];
const LOOKUP_TEXT: usize = 0x0375_d280;
const LOOKUP_PROLOGUE: [u8; 7] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x40];
const ADD_TAB: usize = 0x023a_5790;
const ADD_TAB_PROLOGUE: [u8; 14] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x40];
const COUNT_ROWS: usize = 0x0239_e0a0;
const COUNT_ROWS_PROLOGUE: [u8; 9] = [0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x28];

/// Functions of the title this module calls as they are.
const FIND_GROUP: usize = 0x0239_e120;
const GROW_GROUP: usize = 0x022b_e480;
const SET_WORD: usize = 0x023a_38e0;
const PUBLISH_ENABLED: usize = 0x0239_eec0;
const NEW_EVENT: usize = 0x022f_dff0;
const POST_EVENT: usize = 0x0583_f040;
/// Where the title keeps its UI event queue.
const EVENT_QUEUE: usize = 0x0999_abd8;
/// The class of the event that makes the provider publish the focused row again.
const REFRESH_EVENT: usize = 0x062f_35c0;
const SETTINGS_CHANNEL: u32 = 0x7241_7e17;

/// The parts of the title's whole-number row a row of ours takes over: the
/// virtual functions that need nothing of the setting behind the row, and
/// the two parts the info panel reads the name and the description through.
const ROW_INTERFACE: usize = 0x023a_34a0;
const ROW_STRUCTURE: usize = 0x0238_1c20;
const ROW_NO_TYPE: usize = 0x0018_ab70;
const ROW_SINK_AT: usize = 0x022f_bba0;
const ROW_NAME_PART: usize = 0x061c_5df0;
const ROW_ABOUT_PART: usize = 0x061c_5e20;

/// In the provider's list of the open tab: the tab, and its groups.
const TAB_AT: usize = 0x22c;
/// The widget of a row, by the name the Settings screen makes it under.
const STEPPER: u32 = 0xe870_16bd;
/// Member names of a row's data, as the title hashes them (with their case).
const VALUE: u32 = 0xf4e5_3011;
const MAXIMUM: u32 = 0x2463_6400;
const INDEX: u32 = 0x3dbc_f2f4;
const RANGE_SIZE: u32 = 0x3790_f4f2;
const TEXT: u32 = 0x47eb_954c;

/// Tabs of the title, by the hash its settings name their tab with.
const DISPLAY: u32 = 0x8cb1_18f1;
const CAMERA: u32 = 0xb2a8_1841;
/// Tabs of ours. Any hash no setting of the title names will do.
const GRAPHICS: u32 = joaat("larp_settings_graphics");
const ADVANCED: u32 = joaat("larp_settings_advanced_graphics");
/// The look of a tab's list that every tab but the title's first and last has.
const PLAIN_TAB: u32 = 0xe4df_46d5;
/// Groups of the title's Display tab, by the text key of their subheader.
const DISPLAY_GROUP: u32 = 0xc399_a717;
const EFFECTS_GROUP: u32 = 0x9685_1f91;
/// The order of our first new group in a tab. The title's are far below.
const NEW_GROUPS: u32 = 1 << 16;

/// A layout file is known by the hash of its first bytes, which is all the
/// title has in memory when it opens one.
const PREFIX: usize = 4096;
/// The title's stepper row: its size, and the BLAKE3 of its prefix.
const STEPPER_ROW: (usize, &str) = (10_680, "e633ad34df596df2cdc166efb0437f02745dba9aaebbae4e0e0de318ea796af1");
/// A stream given to the title is freed this long after its reader is gone.
const STREAM_GRACE: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    /// A group of the title, by its subheader's text key. `true`: our rows
    /// go before its own.
    Stock(u32, bool),
    /// A group of ours under this subheader, after the title's groups.
    New(&'static str),
}

/// Where an option is in the title's menu, and what it is called there.
struct Place {
    key: &'static str,
    tab: u32,
    group: Group,
    name: &'static str,
    about: &'static str,
}

const fn place(key: &'static str, tab: u32, group: Group, name: &'static str, about: &'static str) -> Place {
    Place { key, tab, group, name, about }
}

const SCREEN: Group = Group::Stock(DISPLAY_GROUP, true);
const EFFECTS: Group = Group::Stock(EFFECTS_GROUP, false);
const UPSCALING: Group = Group::New("Upscaling");
const FRAMES: Group = Group::New("Frame Generation");
const QUALITY: Group = Group::New("Quality");

/// The options with a place of their own, in the order of their rows. An
/// option that is not here is a row of Graphics under Quality, and one of
/// the untested fields a row of Advanced Graphics, under its own label.
#[rustfmt::skip]
const PLACES: [Place; 36] = [
    place("display_mode", DISPLAY, SCREEN, "Screen Type", "Borderless fills the whole screen and switches to other windows at once. Windowed is a window with a frame that can be moved. Alt+Enter switches between them."),
    place("frame_rate", DISPLAY, SCREEN, "Frame Rate Limit", "Sets the number of frames per second the game aims for."),
    place("sync_interval", DISPLAY, SCREEN, "VSync", "Sets how many screen refreshes each frame is shown for. This only sets the frame rate while Frame Rate Limit is 0."),
    place("gamma", DISPLAY, SCREEN, "Gamma", "Adjusts the gamma of the picture. The game's default is 15."),
    place("hdr", DISPLAY, SCREEN, "HDR Output", "Displays the game in HDR10. HDR must be turned on in Windows for this screen, otherwise the game stays in SDR."),
    place("panel_scale", DISPLAY, Group::Stock(DISPLAY_GROUP, false), "Performance Overlay Size", "Adjusts the size of the performance overlay and its text. Press F9 to show or hide the overlay."),
    place("motion_blur", DISPLAY, EFFECTS, "Motion Blur", "Turns the blur of fast movement on or off."),
    place("motion_blur_limit", DISPLAY, EFFECTS, "Motion Blur Limit", "Sets the longest blur a movement can leave. The game's default is 16."),
    place("motion_blur_scale", DISPLAY, EFFECTS, "Motion Blur Scale", "Adjusts the length of the blur a movement leaves. The game's default is 1."),
    place("depth_of_field", DISPLAY, EFFECTS, "Depth of Field", "Experimental. Off keeps everything in focus."),
    place("vignette", DISPLAY, EFFECTS, "Vignette", "Experimental. Off stops the corners of the picture from being darkened."),
    place("aim_vignette", DISPLAY, EFFECTS, "Aiming and Speed Vignette", "Experimental. Off removes the dark vignette shown while aiming or moving fast. The exposure then also stays as it is."),
    place("dark_edges", DISPLAY, EFFECTS, "Screen Edge Darkening", "Experimental. Off stops the edges of the screen from being darkened. Turn it back on if square blocks appear."),
    place("heat_haze", DISPLAY, EFFECTS, "Heat Haze", "Experimental. Off removes the shimmer of hot air. Sky and atmosphere stay as they are."),
    place("first_person", CAMERA, Group::New("First Person"), "First Person View", "Switches to the character's view on foot and in vehicles. F7 also switches it."),
    place("first_person_fov", CAMERA, Group::New("First Person"), "First Person Field of View", "Adjusts the horizontal field of view in First Person View, measured at 16:9. Zooming still works."),
    place("upscaler", GRAPHICS, UPSCALING, "Upscaling", "Selects what scales the rendered picture up to the resolution. Game Default uses the game's own temporal upscaling. DLSS, FSR and XeSS let you choose the render scale."),
    place("upscaler_mode", GRAPHICS, UPSCALING, "Upscaling Quality", "Sets the resolution the game is rendered at before upscaling. Higher quality renders more pixels and costs performance."),
    place("upscaler_sharpening", GRAPHICS, UPSCALING, "Sharpening", "Adjusts how much the upscaled picture is sharpened."),
    place("upscaler_sharpener", GRAPHICS, UPSCALING, "DLSS Sharpening Filter", "Selects the filter that sharpens the picture while DLSS is in use."),
    place("ray_reconstruction", GRAPHICS, UPSCALING, "DLSS Ray Reconstruction", "Uses DLSS to remove the noise of ray traced reflections and shadows."),
    place("neural_rendering", GRAPHICS, UPSCALING, "Neural Rendering", "Experimental. Requires a GeForce RTX card on Windows, DLSS, FSR or XeSS upscaling, and the runtime from Get Runtimes in the launcher. Costs performance and video memory."),
    place("neural_rendering_scale", GRAPHICS, UPSCALING, "Neural Rendering Resolution", "Sets the resolution Neural Rendering works at. Lower settings cost less performance and lose fine detail."),
    place("scaling_mode", GRAPHICS, UPSCALING, "Resolution Scale", "Sets the game's own render resolution as a part of the resolution. Not used while DLSS, FSR or XeSS upscaling is on."),
    place("taa", GRAPHICS, UPSCALING, "Temporal Anti-Aliasing", "Turns the game's temporal anti-aliasing on or off."),
    place("frame_generation", GRAPHICS, FRAMES, "Frame Generation", "Generates extra frames between the rendered ones. Requires DLSS, FSR or XeSS upscaling."),
    place("frame_generator", GRAPHICS, FRAMES, "Frame Generation Type", "Selects what generates the extra frames: NVIDIA DLSS, AMD FSR or Intel XeSS."),
    place("reflex", GRAPHICS, FRAMES, "NVIDIA Reflex Low Latency", "Reduces the delay between your input and the picture on NVIDIA cards. Boost also keeps the card at its highest clock speed."),
    place("frame_warp", GRAPHICS, FRAMES, "NVIDIA Reflex 2 Frame Warp", "Experimental. Warps the 3D view to your latest aim just before it is shown. Requires a GeForce RTX card, nvngx_latewarp.dll and DLSS, FSR or XeSS upscaling. Works alone or with DLSS Frame Generation, not with FSR or XeSS Frame Generation."),
    place("frame_warp_reach", GRAPHICS, FRAMES, "Frame Warp Reach", "Sets how many degrees Frame Warp may turn a frame. Settings above 1.9 smear edges more."),
    place("texture_detail", GRAPHICS, QUALITY, "Texture Quality", "Lower settings use less video memory. Lower this if the video memory of your card fills up."),
    place("draw_scale", GRAPHICS, QUALITY, "Distance Scaling", "Adjusts the distance at which objects and grass are shown in detail."),
    place("crowd_density", GRAPHICS, QUALITY, "Population Density", "Adjusts the number of pedestrians in the world."),
    place("traffic_density", GRAPHICS, QUALITY, "Traffic Density", "Adjusts the number of moving and parked vehicles in the world."),
    place("rain_fix", GRAPHICS, QUALITY, "Rain Fix", "Default follows the Rain Fix setting of the launcher. On and Off override it at once. Missions and cutscenes keep their own rain."),
    place("desired_fps", ADVANCED, Group::New("Advanced Graphics"), "Target Frame Rate", "A frame rate the game keeps beside the Frame Rate Limit. No effect of it is known."),
];

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// "Sun shadow quality" as the title writes a row's name.
fn title_case(label: &str) -> String {
    label.split(' ').map(capitalized).collect::<Vec<_>>().join(" ")
}

/// A choice's text as the title would write it. "title" is the layer's word
/// for the value the title has when the file sets none.
fn shown(text: &str) -> String {
    match text.strip_prefix("title") {
        Some(rest) => format!("Default{rest}"),
        None => capitalized(text),
    }
}

fn fixed(s: &State, o: usize) -> Option<&'static str> {
    s.opts[o].def.env.filter(|_| s.opts[o].env.is_some())
}

fn about(s: &State, o: usize, text: &str) -> String {
    let note = match (fixed(s, o), s.opts[o].when(s.live)) {
        (Some(var), _) => format!(" Set by {var} for this session. It cannot be changed here."),
        (None, When::Now) => String::new(),
        (None, When::Reset) => " The picture resets for a moment when this is changed.".to_owned(),
        (None, When::Start(_)) => " Changes take effect the next time the game is started.".to_owned(),
    };
    format!("{text}{note}")
}

#[derive(Default)]
struct Texts {
    by_key: HashMap<u32, CString>,
}

static TEXTS: RwLock<Option<Texts>> = RwLock::new(None);

/// The key the title can ask the text for. The same text has one key.
fn text_key(text: &str) -> u32 {
    let Ok(wanted) = CString::new(text.replace('\0', "")) else { return 0 };
    let mut guard = TEXTS.write().unwrap_or_else(|e| e.into_inner());
    let texts = &mut guard.get_or_insert_with(Texts::default).by_key;
    // The salt moves on from 0, which a row without a text has, and from a
    // key another text of ours already has.
    let mut salt = 0u32;
    loop {
        let key = joaat(&format!("larp_text_{salt}_{text}"));
        match texts.get(&key) {
            Some(have) if *have == wanted => return key,
            None if key != 0 => {
                texts.insert(key, wanted);
                return key;
            }
            _ => salt += 1,
        }
    }
}

type LookupText = unsafe extern "system" fn(*mut u8, u32, u32) -> *const c_char;
static STOCK_LOOKUP: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn lookup_text(cache: *mut u8, key: u32, policy: u32) -> *const c_char {
    // A text is never taken out, and its bytes do not move when the map grows.
    let ours = TEXTS.read().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|t| t.by_key.get(&key).map(|text| text.as_ptr()));
    if let Some(text) = ours {
        return text;
    }
    // SAFETY: the title's own lookup, with the title's arguments.
    unsafe { std::mem::transmute::<usize, LookupText>(STOCK_LOOKUP.load(Ordering::Acquire))(cache, key, policy) }
}

/// What a row shows of its option now.
struct View {
    /// The choices the row steps through (0 is the default, then the option's own).
    offered: Vec<usize>,
    /// The place of the option's choice in `offered`.
    at: u32,
    text: u32,
    /// An environment variable fixes the value, so the row cannot be stepped.
    locked: bool,
}

fn view(s: &State, o: usize) -> View {
    let opt = &s.opts[o];
    let current = menu::index(opt.wanted);
    if let (Some(_), Some((_, value))) = (fixed(s, o), &opt.env) {
        return View { offered: vec![current], at: 0, text: text_key(&shown(&opt.number(*value))), locked: true };
    }
    // A choice the menu leaves out stays while it is the one in the file.
    let offered = (0..=opt.def.choices.len()).filter(|&i| i == current || !menu::hidden(opt.def, i)).collect::<Vec<_>>();
    let at = offered.iter().position(|&i| i == current).unwrap_or(0) as u32;
    View { offered, at, text: text_key(&shown(&opt.text(opt.wanted))), locked: false }
}

/// A row to be made: its option, the keys of its name and description.
struct Made {
    opt: usize,
    name: u32,
    about: u32,
    view: View,
}

/// The rows of ours in the title's tab `tab`, by group, in the order of
/// `PLACES` and then of the options.
fn sections(s: &State, tab: u32) -> Vec<(Group, Vec<Made>)> {
    let mut sections: Vec<(Group, Vec<Made>)> = Vec::new();
    let mut add = |group: Group, opt: usize, name: &str, text: &str| {
        let made = Made { opt, name: text_key(name), about: text_key(&about(s, opt, text)), view: view(s, opt) };
        match sections.iter_mut().find(|section| section.0 == group) {
            Some(section) => section.1.push(made),
            None => sections.push((group, vec![made])),
        }
    };
    let listed = |o: &usize| menu::listed(s.opts[*o].def);
    for place in PLACES.iter().filter(|place| place.tab == tab) {
        if let Some(o) = (0..s.opts.len()).filter(listed).find(|&o| s.opts[o].def.key == place.key) {
            add(place.group, o, place.name, place.about);
        }
    }
    for o in (0..s.opts.len()).filter(listed) {
        let def = s.opts[o].def;
        if PLACES.iter().any(|place| place.key == def.key) {
            continue;
        }
        let (home, group) = match def.page {
            Page::Picture => (GRAPHICS, QUALITY),
            Page::Untested => (ADVANCED, Group::New("Advanced Graphics")),
        };
        if home == tab {
            add(group, o, &title_case(def.label), def.about);
        }
    }
    sections
}

/// The title's whole-number row, as far as its menu reads it, and after
/// that what is ours. The title finds the members by these offsets.
#[repr(C)]
struct Row {
    virtuals: *const usize,
    name_part: usize,
    about_part: usize,
    order: u32,
    name: u32,
    about: u32,
    info_box: u32,
    locked_text: u32,
    unused: [u32; 2],
    widget: u32,
    /// 0 for a row that can be stepped, 1 for one that cannot.
    state: u8,
    enabled: u8,
    can_restore: u8,
    /// The title's setting behind the row. A row of ours has none.
    member: [usize; 2],
    storage: *mut u32,
    converter: u32,
    text: u32,
    sink: *const usize,
    value: u32,
    minimum: u32,
    maximum: u32,
    step: u32,
    index: u32,
    range_size: u32,
    cell: u32,
    opt: usize,
    offered: Vec<usize>,
}

const _: () = {
    assert!(offset_of!(Row, name) == 0x1c);
    assert!(offset_of!(Row, widget) == 0x34);
    assert!(offset_of!(Row, state) == 0x38);
    assert!(offset_of!(Row, member) == 0x40);
    assert!(offset_of!(Row, storage) == 0x50);
    assert!(offset_of!(Row, text) == 0x5c);
    assert!(offset_of!(Row, sink) == 0x60);
    assert!(offset_of!(Row, value) == 0x68);
    assert!(offset_of!(Row, range_size) == 0x7c);
    assert!(offset_of!(Row, cell) == 0x80);
};

/// A group of the open tab, as the title lays it out.
#[repr(C)]
struct GroupOf {
    capacity: u32,
    count: u32,
    rows: *mut *mut Row,
    key: u32,
    order: u32,
    visible: u8,
}

type FindGroup = unsafe extern "system" fn(*mut u8, *const [u32; 2]) -> *mut GroupOf;
type GrowGroup = unsafe extern "system" fn(*mut GroupOf, u32);
type SetWord = unsafe extern "system" fn(*mut u32, u32, *mut u8, u32);
type PublishEnabled = unsafe extern "system" fn(*mut Row, *mut u8);
type NewEvent = unsafe extern "system" fn(*mut u64, *const u32) -> *mut u64;
type PostEvent = unsafe extern "system" fn(*mut u8, *mut u64);
type AddTab = unsafe extern "system" fn(*mut u8, *const u32, u32, u32, u32);
type CountRows = unsafe extern "system" fn(*mut u8, *mut i32) -> i32;

/// The title's image, and the two tables of virtual functions of a row.
struct Image {
    base: usize,
    row: [usize; 10],
    sink: [usize; 2],
}

static IMAGE: OnceLock<Image> = OnceLock::new();
static STOCK_ADD_TAB: AtomicUsize = AtomicUsize::new(0);
static STOCK_COUNT_ROWS: AtomicUsize = AtomicUsize::new(0);

/// A function of the title at `at`.
///
/// # Safety
/// `F` is the type of the function there.
unsafe fn title<F: Copy>(image: &Image, at: usize) -> F {
    let address = image.base + at;
    // SAFETY: by contract, and a function pointer has the size of an address.
    unsafe { std::mem::transmute_copy::<usize, F>(&address) }
}

/// Rows the title destroyed. They are used again and never freed, because
/// the title keeps parts of the focused row for its info panel.
static SPARE: Mutex<Vec<usize>> = Mutex::new(Vec::new());

fn spare() -> MutexGuard<'static, Vec<usize>> {
    SPARE.lock().unwrap_or_else(|e| e.into_inner())
}

fn new_row(image: &Image, made: Made, order: u32) -> *mut Row {
    let last = made.view.offered.len().saturating_sub(1) as u32;
    let row = Row {
        virtuals: image.row.as_ptr(),
        name_part: image.base + ROW_NAME_PART,
        about_part: image.base + ROW_ABOUT_PART,
        order,
        name: made.name,
        about: made.about,
        info_box: 0,
        locked_text: 0,
        unused: [0; 2],
        widget: STEPPER,
        state: u8::from(made.view.locked),
        enabled: u8::from(!made.view.locked),
        can_restore: 0,
        member: [0; 2],
        storage: std::ptr::null_mut(),
        converter: 0,
        text: made.view.text,
        sink: image.sink.as_ptr(),
        value: made.view.at,
        minimum: 0,
        maximum: last,
        step: 1,
        index: made.view.at,
        range_size: last,
        cell: 0,
        opt: made.opt,
        offered: made.view.offered,
    };
    let at = match spare().pop() {
        Some(at) => {
            let at = at as *mut Row;
            // SAFETY: a row of ours the title has destroyed.
            unsafe { *at = row };
            at
        }
        None => Box::into_raw(Box::new(row)),
    };
    // SAFETY: the row just made.
    unsafe { (*at).storage = &raw mut (*at).cell };
    at
}

unsafe extern "system" fn row_destroyed(row: *mut Row, _flags: u32) -> *mut Row {
    spare().push(row as usize);
    row
}

/// A row of ours is none of the title's row types, so the title's code for
/// the setting behind a row (restore to default, the previews) passes it by.
unsafe extern "system" fn row_is(_row: *mut Row, _kind: *const u32) -> bool {
    false
}

unsafe extern "system" fn row_started(_row: *mut Row) {}

unsafe extern "system" fn row_shown(_row: *mut Row) -> bool {
    true
}

/// The title's call for a row on screen: what changed of the row's data is
/// written to the row and told to its widget.
unsafe extern "system" fn row_published(row: *mut Row, path: *mut u8) {
    let Some(image) = IMAGE.get() else { return };
    // SAFETY: a row of ours.
    let opt = unsafe { (*row).opt };
    // The settings are let go before the title is called: it may come back
    // for a text.
    let Some(view) = state().as_ref().filter(|s| opt < s.opts.len()).map(|s| view(s, opt)) else {
        return;
    };
    let last = view.offered.len().saturating_sub(1) as u32;
    // SAFETY: the row, the title's path to it, and the title's own setters
    // for members of these types.
    unsafe {
        let set: SetWord = title(image, SET_WORD);
        (*row).offered = view.offered;
        (*row).state = u8::from(view.locked);
        title::<PublishEnabled>(image, PUBLISH_ENABLED)(row, path);
        set(&raw mut (*row).maximum, last, path, MAXIMUM);
        set(&raw mut (*row).value, view.at, path, VALUE);
        set(&raw mut (*row).index, view.at, path, INDEX);
        set(&raw mut (*row).range_size, last, path, RANGE_SIZE);
        set(&raw mut (*row).text, view.text, path, TEXT);
    }
}

unsafe extern "system" fn sink_destroyed(sink: *mut usize, _flags: u32) -> *mut usize {
    sink
}

/// The title's call after the widget wrote the row's value: the player
/// stepped the row.
unsafe extern "system" fn value_set(sink: *mut usize) {
    // SAFETY: the sink is a part of a row of ours, which nothing else reads
    // during this call.
    let row = unsafe { &*sink.cast::<u8>().sub(offset_of!(Row, sink)).cast::<Row>() };
    let (opt, picked) = (row.opt, row.offered.get(row.value as usize).copied());
    {
        let mut guard = state();
        let Some(s) = guard.as_mut().filter(|s| opt < s.opts.len()) else { return };
        // The row's own publishing comes back here with the value it has.
        if picked == Some(menu::index(s.opts[opt].wanted)) {
            return;
        }
        if let Some(to) = picked.filter(|_| fixed(s, opt).is_none()) {
            tracing::info!(option = s.opts[opt].def.key, to = %s.opts[opt].text(menu::pick(to)), "settings: row stepped");
            menu::change(s, opt, menu::pick(to));
        }
    }
    // The widget shows the new value by itself, but not its text and its
    // "2 / 5". The title's rows get those the same way.
    // SAFETY: on the title's UI thread, like the title's own rows.
    unsafe { refresh() };
}

/// Asks the provider to publish the focused row again, when the title next
/// handles its UI events.
unsafe fn refresh() {
    let Some(image) = IMAGE.get() else { return };
    // SAFETY: the title's event queue, and an event made and sent the way
    // the title's rows do it. The title copies the event.
    unsafe {
        let queue = ((image.base + EVENT_QUEUE) as *const *mut u8).read_unaligned();
        if queue.is_null() {
            return;
        }
        let mut event = [0u64; 4];
        title::<NewEvent>(image, NEW_EVENT)(event.as_mut_ptr(), &SETTINGS_CHANNEL);
        event[0] = (image.base + REFRESH_EVENT) as u64;
        title::<PostEvent>(image, POST_EVENT)(queue, event.as_mut_ptr());
    }
}

/// Adds `made` to the group `place` of the provider's list `source`.
/// Returns the list entries that came with them.
unsafe fn add_rows(image: &Image, source: *mut u8, rows: *mut i32, place: Group, made: Vec<Made>, nth: u32) -> i32 {
    let (key, front) = match place {
        Group::Stock(key, front) => (key, front),
        Group::New(title) => (text_key(title), false),
    };
    let more = made.len();
    // SAFETY: the title's list of the open tab, on the thread that builds
    // it, and its own functions to find or make a group and to grow one.
    unsafe {
        let group = title::<FindGroup>(image, FIND_GROUP)(source, &[key, NEW_GROUPS + nth]);
        if group.is_null() {
            return 0;
        }
        let had = (*group).count as usize;
        if had + more > (*group).capacity as usize {
            title::<GrowGroup>(image, GROW_GROUP)(group, (had + more) as u32);
        }
        let list = (*group).rows;
        if list.is_null() || had + more > (*group).capacity as usize {
            return 0;
        }
        let first = if front {
            std::ptr::copy(list, list.add(more), had);
            0
        } else {
            had
        };
        // A row's order is only the key of the title's sort of a group. That
        // sort has one call site, in the function `count_rows` wraps, and has
        // run by now, so these numbers never meet the title's own.
        for (i, made) in made.into_iter().enumerate() {
            list.add(first + i).write(new_row(image, made, (first + i) as u32));
        }
        (*group).count = (had + more) as u32;
        *rows += more as i32;
        // A group with a row on screen is a subheader and a space more.
        let new = (*group).visible == 0;
        (*group).visible = 1;
        more as i32 + if new { 2 } else { 0 }
    }
}

/// In place of the title's function that sorts the open tab's groups and
/// rows and counts the list entries they make.
unsafe extern "system" fn count_rows(source: *mut u8, rows: *mut i32) -> i32 {
    // SAFETY: the title's own function, with the title's arguments.
    let mut entries = unsafe { std::mem::transmute::<usize, CountRows>(STOCK_COUNT_ROWS.load(Ordering::Acquire))(source, rows) };
    let Some(image) = IMAGE.get() else { return entries };
    // SAFETY: the list holds the tab it is built for.
    let tab = unsafe { source.add(TAB_AT).cast::<u32>().read_unaligned() };
    let sections = state().as_ref().map(|s| sections(s, tab)).unwrap_or_default();
    for (nth, (group, made)) in sections.into_iter().enumerate() {
        // SAFETY: the list the title is building.
        entries += unsafe { add_rows(image, source, rows, group, made, nth as u32) };
    }
    entries
}

/// In place of the title's function that adds a tab to the Settings menu.
unsafe extern "system" fn add_tab(provider: *mut u8, tab: *const u32, id: u32, label: u32, look: u32) {
    // SAFETY: the title's own function.
    let stock = unsafe { std::mem::transmute::<usize, AddTab>(STOCK_ADD_TAB.load(Ordering::Acquire)) };
    // SAFETY: the title's arguments.
    unsafe { stock(provider, tab, id, label, look) };
    // SAFETY: the title passes the tab by address.
    if tab.is_null() || unsafe { tab.read_unaligned() } != DISPLAY {
        return;
    }
    for (ours, name) in [(GRAPHICS, "Graphics"), (ADVANCED, "Advanced Graphics")] {
        // SAFETY: as the title adds its own tabs.
        unsafe { stock(provider, &ours, ours, text_key(name), PLAIN_TAB) };
    }
}

/// Streams handed to the title in place of its own, with their bytes, and
/// when the reader of each was destroyed.
type Streams = Vec<(Box<[u64; 6]>, Vec<u8>, Option<Instant>)>;

static STREAMS: Mutex<Streams> = Mutex::new(Vec::new());

fn streams() -> MutexGuard<'static, Streams> {
    STREAMS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The title's stepper row with the text of a row of ours.
fn patched(stock: &[u8]) -> Option<Vec<u8>> {
    let made = Doc::parse(stock).map_err(|e| e.to_string()).and_then(|doc| settings_row::patched(&doc).map_err(|e| e.to_string()));
    match made {
        Ok(doc) => Some(doc.write()),
        Err(e) => {
            tracing::warn!(%e, "settings: the title's stepper row is not as expected, our rows show no value");
            None
        }
    }
}

type ReadStream = unsafe extern "system" fn(*mut u64, *mut u8, u32) -> u32;

/// The whole file behind the title's stream `fields`, of which `first` is in
/// its buffer and `total` the known size. Reads through a copy of the stream
/// with a buffer of ours, so the title's own is left as it was.
unsafe fn whole(image: &Image, fields: [u64; 6], first: &[u8], position: usize, total: usize) -> Option<Vec<u8>> {
    let capacity = fields[5] as u32 as usize;
    let mut staging = vec![0u8; capacity];
    staging[..first.len()].copy_from_slice(first);
    let mut reader = fields;
    reader[2] = staging.as_mut_ptr() as u64;
    let mut stock = vec![0u8; total];
    let rest = total.checked_sub(position)?;
    // SAFETY: the title's stream reader on a copy of its stream, into a
    // buffer of `rest` bytes.
    let read = unsafe { title::<ReadStream>(image, READ_STREAM)(reader.as_mut_ptr(), stock.as_mut_ptr().add(position), rest as u32) };
    stock[..position].copy_from_slice(&first[..position]);
    (read as usize == rest).then_some(stock)
}

unsafe extern "C" fn opened(regs: *mut Regs) {
    let Some(image) = IMAGE.get() else { return };
    // SAFETY: the saved registers of the call that makes a layout reader,
    // whose second argument is the stream.
    let stream = unsafe { (*regs).rdx } as *const [u64; 6];
    if stream.is_null() {
        return;
    }
    // SAFETY: the title's stream object.
    let fields = unsafe { stream.read_unaligned() };
    let buffer = fields[2] as *const u8;
    let position = fields[4] as u32 as usize;
    let size = (fields[4] >> 32) as usize;
    let capacity = fields[5] as u32 as usize;
    if buffer.is_null() || fields[3] != 0 || position != 4 || size < PREFIX || !(size..=65_536).contains(&capacity) {
        return;
    }
    // SAFETY: the stream's buffer holds `size` bytes.
    let first = unsafe { std::slice::from_raw_parts(buffer, size) };
    if !first.starts_with(b"RBF0") || blake3::hash(&first[..PREFIX]).to_hex().as_str() != STEPPER_ROW.1 {
        return;
    }
    // SAFETY: `first` is the stream's buffer and the size is its file's.
    let Some(stock) = (unsafe { whole(image, fields, first, position, STEPPER_ROW.0) }) else {
        tracing::warn!("settings: the title's stepper row was not read whole, our rows show no value");
        return;
    };
    let Some(mut bytes) = patched(&stock) else { return };
    let mut shadow = Box::new(fields);
    shadow[2] = bytes.as_mut_ptr() as u64;
    shadow[4] = ((bytes.len() as u64) << 32) | position as u64;
    shadow[5] = bytes.len() as u64;
    // SAFETY: the saved registers, see above.
    unsafe { (*regs).rdx = shadow.as_ptr() as u64 };
    let mut streams = streams();
    streams.retain(|(_, _, gone)| gone.is_none_or(|at| at.elapsed() < STREAM_GRACE));
    streams.push((shadow, bytes, None));
}

unsafe extern "C" fn reader_destroyed(regs: *mut Regs) {
    // SAFETY: the saved registers of the reader's destructor, whose
    // argument is the reader. It holds its stream in its second word.
    let reader = unsafe { (*regs).rcx } as *const u64;
    if reader.is_null() {
        return;
    }
    // SAFETY: as above.
    let stream = unsafe { reader.add(1).read_unaligned() };
    if let Some(entry) = streams().iter_mut().find(|(shadow, ..)| shadow.as_ptr() as u64 == stream) {
        entry.2 = Some(Instant::now());
    }
}

/// Installs the hooks for the build these offsets are of, when
/// `LARP_NATIVE_SETTINGS=1` asks for them. Without them the options are on
/// F10 alone.
pub fn install_for(blake3_hex: &str, base: usize) {
    // Keep this opt-in until the rows have been seen working on more than
    // one machine.
    if !std::env::var("LARP_NATIVE_SETTINGS").is_ok_and(|v| v.trim() == "1") {
        return;
    }
    if blake3_hex != crate::mouselook::BUILD {
        tracing::info!("settings: on F10 only (no hooks for this build)");
        return;
    }
    // SAFETY: the image of the build at `base`, before the title runs.
    match unsafe { install(base) } {
        Ok(()) => tracing::info!("settings: in the title's Settings menu"),
        Err(e) => tracing::warn!(%e, "settings: on F10 only, not in the title's menu"),
    }
}

/// # Safety
/// `base` is the mapped title image of the build, and no title thread runs.
unsafe fn install(base: usize) -> Result<(), String> {
    fn text(e: impl std::fmt::Display) -> String {
        e.to_string()
    }
    // Checked before anything is changed, so the title's menu is whole or
    // untouched.
    for (at, prologue) in [(LOOKUP_TEXT, &LOOKUP_PROLOGUE[..]), (ADD_TAB, &ADD_TAB_PROLOGUE[..]), (COUNT_ROWS, &COUNT_ROWS_PROLOGUE[..])] {
        // SAFETY: mapped code of the image.
        if unsafe { std::slice::from_raw_parts((base + at) as *const u8, prologue.len()) } != prologue {
            return Err(format!("the title's code at {at:#x} is not the build's"));
        }
    }
    let image = IMAGE.get_or_init(|| Image {
        base,
        row: [
            row_destroyed as *const () as usize,
            base + ROW_INTERFACE,
            base + ROW_STRUCTURE,
            row_is as *const () as usize,
            base + ROW_NO_TYPE,
            base + ROW_NO_TYPE,
            base + ROW_SINK_AT,
            row_started as *const () as usize,
            row_shown as *const () as usize,
            row_published as *const () as usize,
        ],
        sink: [sink_destroyed as *const () as usize, value_set as *const () as usize],
    });
    if image.base != base {
        return Err("installed for another image".to_owned());
    }
    // SAFETY: by contract, with the bytes each hook expects checked.
    unsafe {
        callhook::hook_entry(base + DESTROY_READER, &DESTROY_PROLOGUE, reader_destroyed).map_err(text)?;
        let stock = callhook::replace_entry(base + LOOKUP_TEXT, &LOOKUP_PROLOGUE, lookup_text as *const () as usize).map_err(text)?;
        STOCK_LOOKUP.store(stock, Ordering::Release);
        for call in RBF_CALLS {
            callhook::redirect_call(base + call, base + RBF_CONSTRUCTOR, opened).map_err(text)?;
        }
        let stock = callhook::replace_entry(base + COUNT_ROWS, &COUNT_ROWS_PROLOGUE, count_rows as *const () as usize).map_err(text)?;
        STOCK_COUNT_ROWS.store(stock, Ordering::Release);
        let stock = callhook::replace_entry(base + ADD_TAB, &ADD_TAB_PROLOGUE, add_tab as *const () as usize).map_err(text)?;
        STOCK_ADD_TAB.store(stock, Ordering::Release);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_are_written_the_way_the_title_writes_them() {
        assert_eq!(shown("quality"), "Quality");
        assert_eq!(shown("1920x1080"), "1920x1080");
        assert_eq!(shown("title (15)"), "Default (15)");
        assert_eq!(shown("default (borderless)"), "Default (borderless)");
        assert_eq!(shown(""), "");
        assert_eq!(title_case("Sun shadow quality"), "Sun Shadow Quality");
    }

    #[test]
    fn a_text_has_one_key_and_no_text_has_the_empty_key() {
        let key = text_key("Screen Type");
        assert_ne!(key, 0);
        assert_eq!(text_key("Screen Type"), key);
        assert_ne!(text_key("Resolution"), key);
        // SAFETY: the stock lookup is not reached for a key of ours.
        let text = unsafe { lookup_text(std::ptr::null_mut(), key, 0) };
        // SAFETY: a text of ours ends with a NUL.
        assert_eq!(unsafe { std::ffi::CStr::from_ptr(text) }.to_str(), Ok("Screen Type"));
    }

    #[test]
    fn every_place_names_an_option_once() {
        let known = larp_game::settings::SETTINGS.iter().map(|def| def.key).collect::<Vec<_>>();
        for (i, place) in PLACES.iter().enumerate() {
            assert!(known.contains(&place.key), "{} is no option", place.key);
            assert!(PLACES[..i].iter().all(|other| other.key != place.key), "{} twice", place.key);
        }
    }
}
