//! Hands the redrawn icon movie to the title.
//!
//! The UI runtime asks one title function, through a pointer, for the address
//! of every movie it loads. [`install`] puts [`movie_address`] in that
//! pointer. The streaming store hands a movie over as an address in memory;
//! when that movie is the icon movie, a redrawn copy is kept. A movie that
//! later loads the icon movie by name is answered with the copy's address;
//! one that asks while the copy is still being drawn gets the original.
//! Nothing else about a request changes.
//!
//! The copy carries every look, each under its own class names. A second
//! hook ([`class_lookup`]) answers the title's lookup of an icon class with a
//! live icon that holds all the looks and shows the one [`Pick`] gives now,
//! so prompts already on screen follow the last device used.

use std::cell::OnceCell;
use std::ffi::{CString, c_char, c_void};
use std::mem::offset_of;
use std::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use larp_formats::gfx;
use larp_loader::{LoadedImage, SlotError};

use super::{
    Exported, HookOffsets, ICON_CLASS, LIVE_PLATFORM, LOOK_MARKERS, LOOK_PROBE, Refusal, Style,
    font::Fonts, icon_class, icon_number, with_alternates,
};

/// The size of the buffer a string's text is read into: text of 511 bytes
/// and its NUL at most.
const TEXT_BUFFER_BYTES: usize = 512;
/// The largest movie copied: the icon movie is 28 KB (Series 1.0.2.1), and
/// a larger one costs a copy and a parse on the loading thread for nothing.
const LARGEST_MOVIE_BYTES: usize = 256 << 10;
/// The most distinct icon movies redrawn in one run; the title has one.
const MOST_DRAWN: usize = 8;
/// The most places in the store remembered at once; the oldest go first.
const MOST_STORED: usize = 64;
/// A UI runtime string is a pointer to a block, with flags in these bits
/// (seen in the strings the title passes, Series 1.0.2.1).
const STRING_FLAG_MASK: usize = 3;
/// Where the text starts in a string's block, after a size and a count
/// (seen there too).
const STRING_TEXT_OFFSET_BYTES: usize = 12;

/// A UI runtime string: a pointer to a block, with flags in its low bits.
#[repr(transparent)]
#[derive(Clone, Copy, Debug)]
struct UiString(usize);

/// The start of what the UI runtime passes to describe the movie it wants:
/// the kind of request and the movie's name. The parent's path follows, and
/// is not read.
#[repr(C)]
struct Location {
    kind: u32,
    name: UiString,
}

const _: () = assert!(offset_of!(Location, kind) == 0 && offset_of!(Location, name) == 8);

/// The requests the hook acts on, by the kind the record names (seen in the
/// title's requests while its first screen loads, Series 1.0.2.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Request {
    /// Kind 0: the streaming store has just read the movie into memory.
    HandedOver,
    /// Kind 3: a movie loads another movie by name.
    LoadedByAMovie,
}

impl TryFrom<u32> for Request {
    type Error = u32;

    fn try_from(kind: u32) -> Result<Self, u32> {
        match kind {
            0 => Ok(Self::HandedOver),
            3 => Ok(Self::LoadedByAMovie),
            other => Err(other),
        }
    }
}

type BuildAddress = unsafe extern "system" fn(*mut c_void, *mut UiString, *const Location);
type AssignString = unsafe extern "system" fn(*mut UiString, *const c_char);

/// The title's own functions, set once before the pointer is replaced.
struct Title {
    build_address: BuildAddress,
    assign_string: AssignString,
}

static TITLE: OnceLock<Title> = OnceLock::new();

/// Picks what one load of the icon movie shows: `None` for the title's own
/// Xbox pictures.
pub type Pick = Box<dyn Fn() -> Option<Style> + Send + Sync>;

/// The styles the icon movie is redrawn in when the store hands it over,
/// and what picks among them on each load; set once with the hook.
struct Choice {
    styles: Vec<Style>,
    pick: Pick,
}

static CHOICE: OnceLock<Choice> = OnceLock::new();

/// The styles drawn; key caps until the hook is placed.
fn styles() -> &'static [Style] {
    CHOICE.get().map_or(&[Style::KeyCaps], |choice| &choice.styles)
}

/// What this load shows; key caps until the hook is placed.
fn pick() -> Option<Style> {
    CHOICE.get().map_or(Some(Style::KeyCaps), |choice| (choice.pick)())
}

/// The choice last logged ([`choice_code`]), so that each change is logged
/// once.
static LOGGED: AtomicU8 = AtomicU8::new(u8::MAX);

fn choice_code(style: Option<Style>) -> u8 {
    match style {
        None => 0,
        Some(Style::KeyCaps) => 1,
        Some(Style::PlayStation) => 2,
    }
}

/// Logs what the title loads the icon movie with, when it changed.
fn log_choice(style: Option<Style>) {
    if LOGGED.swap(choice_code(style), Ordering::Relaxed) == choice_code(style) {
        return;
    }
    match style {
        None => tracing::info!("prompts: the title loads the icon movie with its Xbox pictures"),
        Some(Style::KeyCaps) => tracing::info!("prompts: the title loads the icon movie with key caps"),
        Some(Style::PlayStation) => {
            tracing::info!("prompts: the title loads the icon movie with PlayStation symbols");
        }
    }
}

/// Warnings logged once each, however often their cause comes back.
#[derive(Clone, Copy, Debug)]
enum Warning {
    Unreadable,
    NothingDrawn,
    TooManyMovies,
    NoAlternates,
}

static WARNED: AtomicU8 = AtomicU8::new(0);

fn warn_once(warning: Warning) {
    let bit = 1 << warning as u8;
    if WARNED.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
        tracing::warn!(
            ?warning,
            "prompts: the icon movie keeps its gamepad pictures"
        );
    }
}

/// A movie the store handed over and our copy of it redrawn in a style.
struct Drawn {
    original: Box<[u8]>,
    style: Style,
    redrawn: &'static [u8],
}

/// Where the store keeps a movie we serve copies of: one per look its own
/// icon classes show (`None`: the title's Xbox pictures), each exporting
/// every look under its alternate classes ([`with_alternates`]).
struct Stored {
    tag: String,
    address: usize,
    len: usize,
    served: Vec<(Option<Style>, &'static [u8])>,
}

/// A served copy of an icon movie, made once for each distinct original and
/// look of its own icon classes.
struct Combined {
    original: Box<[u8]>,
    base: Option<Style>,
    movie: &'static [u8],
}

/// The redrawn movies, one per distinct original and style; icon movies
/// that could not be redrawn in a style; and where the store keeps each
/// original. A redrawn movie is never freed: the title may read it for as
/// long as it runs.
struct Kept {
    drawn: Vec<Drawn>,
    refused: Vec<(Style, Box<[u8]>)>,
    combined: Vec<Combined>,
    stored: Vec<Stored>,
}

/// Held only to look up or change an entry: never across a call into the
/// title, a redraw or a log line.
static KEPT: Mutex<Kept> = Mutex::new(Kept {
    drawn: Vec::new(),
    refused: Vec::new(),
    combined: Vec::new(),
    stored: Vec::new(),
});

fn kept() -> MutexGuard<'static, Kept> {
    KEPT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Why the hook was not placed.
#[derive(Debug, thiserror::Error)]
pub enum Refused {
    #[error("the pointer does not lead to code of the image")]
    NotATitlePointer,
    #[error("the hook is already placed")]
    AlreadyPlaced,
    #[error(transparent)]
    Slot(#[from] SlotError),
}

/// Replaces the title's movie address pointer with [`movie_address`], which
/// answers each load of the icon movie with it redrawn in the style `pick`
/// gives then, one of `styles`; the title's own movie when `pick` gives
/// none or a style not in `styles`. The pointer is read and checked, and
/// the title's functions kept, before it is written.
///
/// # Safety
///
/// `image` is the mapped and bound image of the build `offsets` belong to,
/// and no title thread runs yet.
pub unsafe fn install(
    image: &LoadedImage,
    offsets: HookOffsets,
    styles: Vec<Style>,
    pick: Pick,
) -> Result<(), Refused> {
    let assign_string = image.code_address(offsets.string_assign.0)?;
    let slot = offsets.movie_address_builder.0;
    // SAFETY: no title thread runs, per the caller.
    let build_address = unsafe { image.read_pointer(slot) }?;
    let builder_offset = build_address
        .checked_sub(image.base())
        .and_then(|offset| u32::try_from(offset).ok())
        .ok_or(Refused::NotATitlePointer)?;
    if image.code_address(builder_offset).is_err() {
        return Err(Refused::NotATitlePointer);
    }
    // SAFETY: both addresses are code of the build the offsets belong to,
    // checked to lie in its code sections, and the types are those
    // functions' arguments.
    let title = unsafe {
        Title {
            build_address: std::mem::transmute::<usize, BuildAddress>(build_address),
            assign_string: std::mem::transmute::<usize, AssignString>(assign_string),
        }
    };
    TITLE.set(title).map_err(|_| Refused::AlreadyPlaced)?;
    CHOICE
        .set(Choice { styles, pick })
        .map_err(|_| Refused::AlreadyPlaced)?;
    let hook: BuildAddress = movie_address;
    // SAFETY: no title thread runs, per the caller.
    unsafe { image.write_pointer(slot, hook as usize) }?;
    // Without the lookup hook, prompts follow the last device used only
    // from the icon movie's next load.
    let lookup = class_lookup as ClassLookup as usize;
    let placed = image.code_address(offsets.class_lookup.0).map_err(|e| e.to_string()).and_then(|at| {
        // SAFETY: the start of the lookup in the build the offsets belong
        // to, whose first bytes are checked against the entry, which holds
        // whole instructions with no relative operand; no title thread
        // runs, per the caller.
        unsafe { larp_loader::detour(at, offsets.class_lookup_entry, &[], lookup, &CLASS_LOOKUP) }
            .map_err(|e| e.to_string())
    });
    if let Err(error) = placed {
        tracing::warn!(%error, "prompts: icons on screen change look only when the icon movie loads again");
    }
    Ok(())
}

/// A movie in memory, as the title's address text names it:
/// `memory:$<address, hex>,<length>,<number>:<tag>`.
#[derive(Debug, PartialEq, Eq)]
struct InMemory<'a> {
    address: usize,
    len: usize,
    tag: &'a str,
}

impl<'a> InMemory<'a> {
    /// `None` when the text names no movie, or one shorter than a movie's
    /// header or larger than this module copies.
    fn parse(text: &'a str) -> Option<Self> {
        let (fields, tag) = text.strip_prefix("memory:$")?.split_once(':')?;
        let mut fields = fields.split(',');
        let address = usize::from_str_radix(fields.next()?, 16).ok()?;
        let len: usize = fields.next()?.parse().ok()?;
        (address != 0 && (gfx::HEADER_BYTES..=LARGEST_MOVIE_BYTES).contains(&len)).then_some(Self {
            address,
            len,
            tag,
        })
    }
}

/// The address text for one of our movies, tagged with the name the movie
/// was asked for by. With the store's own tag in the text instead, the
/// title's screen stayed black (Series 1.0.2.1, measured).
fn address_text(movie: &[u8], name: &str) -> Option<CString> {
    CString::new(format!(
        "memory:${:016X},{},0:darner:{name}",
        movie.as_ptr().addr(),
        movie.len()
    ))
    .ok()
}

/// The text of a UI runtime string, read into a buffer of our own.
struct UiText {
    bytes: [u8; TEXT_BUFFER_BYTES],
    len: usize,
}

impl UiText {
    fn as_str(&self) -> &str {
        self.bytes
            .get(..self.len)
            .and_then(|text| std::str::from_utf8(text).ok())
            .unwrap_or_default()
    }

    /// The text of `string`. `None` when it is empty, does not fit the
    /// buffer with its NUL, or is not UTF-8.
    ///
    /// # Safety
    ///
    /// `string` is a live UI runtime string that no other thread changes.
    unsafe fn read(string: UiString) -> Option<Self> {
        let block = string.0 & !STRING_FLAG_MASK;
        if block == 0 {
            return None;
        }
        let from = block.checked_add(STRING_TEXT_OFFSET_BYTES)? as *const u8;
        let mut text = Self {
            bytes: [0; TEXT_BUFFER_BYTES],
            len: 0,
        };
        for at in 0..TEXT_BUFFER_BYTES {
            // SAFETY: the text ends in a NUL, and the read stops at it.
            let byte = unsafe { from.add(at).read() };
            if byte == 0 {
                text.len = at;
                let valid = std::str::from_utf8(text.bytes.get(..at)?).is_ok();
                return (valid && at > 0).then_some(text);
            }
            *text.bytes.get_mut(at)? = byte;
        }
        None
    }
}

/// A copy of the movie at `memory`; `None` when its header does not name
/// an uncompressed movie of that length.
///
/// # Safety
///
/// `memory` names bytes the title holds readable for this call.
unsafe fn copy_of(memory: &InMemory) -> Option<Box<[u8]>> {
    let from = memory.address as *const u8;
    // SAFETY: the first bytes of the ones the title names; `InMemory`
    // names at least a header's worth.
    let header = unsafe { from.cast::<[u8; gfx::HEADER_BYTES]>().read_unaligned() };
    if !gfx::names_movie(&header, memory.len) {
        return None;
    }
    let mut copy = Vec::with_capacity(memory.len);
    // SAFETY: the title names these bytes, and the copy has room for them;
    // they are copied, since the store reuses its buffer.
    unsafe {
        from.copy_to_nonoverlapping(copy.as_mut_ptr(), memory.len);
        copy.set_len(memory.len);
    }
    Some(copy.into_boxed_slice())
}

/// It is not the icon movie.
struct NotIconMovie;

/// The copy of `original` redrawn in `style`, drawn once for each distinct
/// original and style. `Ok(None)` when the icon movie cannot be drawn in
/// it; an icon movie that cannot be drawn in a style is remembered, and not
/// tried again.
fn mandy_icons(original: &[u8]) -> Option<Vec<u8>> {
    if original.len() != 28148 { return None; }
    let exe = std::env::current_exe().ok()?;
    let pack = exe.parent()?.join("mandy-icons");
    // base.gfx (the stock movie) is optional: with it, only that exact movie is replaced.
    if let Ok(base) = std::fs::read(pack.join("base.gfx")) && base.as_slice() != original { return None; }
    let movie = std::fs::read(pack.join("keyboard.gfx")).ok()?;
    if !gfx::names_movie(movie.get(..gfx::HEADER_BYTES)?.try_into().ok()?, movie.len()) {
        return None;
    }
    tracing::info!("prompts: Mandy icon movie loaded");
    Some(movie)
}

fn redrawn(
    original: &[u8],
    style: Style,
    fonts: &OnceCell<Fonts>,
) -> Result<Option<&'static [u8]>, NotIconMovie> {
    let drawn_before = |kept: &Kept| {
        kept.drawn
            .iter()
            .find(|drawn| drawn.style == style && *drawn.original == *original)
            .map(|drawn| drawn.redrawn)
    };
    let refused_before = |kept: &Kept| {
        kept.refused
            .iter()
            .any(|(refused, movie)| *refused == style && **movie == *original)
    };
    {
        let kept = kept();
        if let Some(redrawn) = drawn_before(&kept) {
            return Ok(Some(redrawn));
        }
        if refused_before(&kept) {
            return Ok(None);
        }
        if kept.drawn.len() >= MOST_DRAWN {
            drop(kept);
            warn_once(Warning::TooManyMovies);
            return Ok(None);
        }
    }
    let glyph = |character| fonts.get_or_init(Fonts::open).glyph(character);
    let artwork = if style == Style::KeyCaps { mandy_icons(original) } else { None };
    let drawn = artwork.map(Ok).unwrap_or_else(|| style.redraw(original, &glyph));
    let drawn = if style == Style::KeyCaps { drawn.map(super::with_zoom_icon) } else { drawn };
    let warning = match drawn {
        Ok(drawn) => {
            let drawn = drawn.into_boxed_slice();
            let mut kept = kept();
            if let Some(redrawn) = drawn_before(&kept) {
                return Ok(Some(redrawn));
            }
            let redrawn: &'static [u8] = Box::leak(drawn);
            kept.drawn.push(Drawn {
                original: original.into(),
                style,
                redrawn,
            });
            drop(kept);
            match style {
                Style::KeyCaps => tracing::info!(
                    bytes = redrawn.len(),
                    "prompts: key caps drawn into the icon movie"
                ),
                Style::PlayStation => tracing::info!(
                    bytes = redrawn.len(),
                    "prompts: PlayStation symbols drawn into the icon movie"
                ),
            }
            return Ok(Some(redrawn));
        }
        Err(Refusal::NotIconMovie) => return Err(NotIconMovie),
        Err(Refusal::Unreadable) => Warning::Unreadable,
        Err(Refusal::NothingDrawn) => Warning::NothingDrawn,
    };
    let mut kept = kept();
    if kept.refused.len() < MOST_DRAWN && !refused_before(&kept) {
        kept.refused.push((style, original.into()));
    }
    drop(kept);
    warn_once(warning);
    Ok(None)
}

/// The copy of `original` served when its own icon classes show `base`:
/// that look (`base_movie`) with every look of `looks` exported under its
/// alternate classes; made once for each distinct original and base.
/// `base_movie` itself when that cannot be made, or the cache is full.
fn combined(
    original: &[u8],
    base: Option<Style>,
    base_movie: &'static [u8],
    looks: &[(Option<Style>, &[u8])],
    driving: &OnceCell<Option<Vec<u8>>>,
    fonts: &OnceCell<Fonts>,
) -> &'static [u8] {
    let made_before = |kept: &Kept| {
        kept.combined
            .iter()
            .find(|made| made.base == base && *made.original == *original)
            .map(|made| made.movie)
    };
    {
        let kept = kept();
        if let Some(movie) = made_before(&kept) {
            return movie;
        }
        if kept.combined.len() >= MOST_DRAWN * 3 {
            return base_movie;
        }
    }
    // Prepare the five extra driving caps once, shared by the combined
    // movies. On a cache hit no font is opened and no movie is redrawn.
    let driving = driving.get_or_init(|| {
        let bound = super::DRIVING_KEYS.get()?;
        if !looks.iter().any(|(style, _)| *style == Some(Style::KeyCaps)) {
            return None;
        }
        let glyph = |character| fonts.get_or_init(Fonts::open).glyph(character);
        super::draw_key_caps(original, &glyph, &|controls| {
            super::labels_for(Some(bound), controls)
        }).ok()
    });
    let (movie, exported) = match with_alternates(base_movie, looks, driving.as_deref()) {
        Ok(made) => made,
        Err(_) => {
            warn_once(Warning::NoAlternates);
            return base_movie;
        }
    };
    let mut kept = kept();
    if let Some(movie) = made_before(&kept) {
        return movie;
    }
    let movie: &'static [u8] = Box::leak(movie.into_boxed_slice());
    kept.combined.push(Combined {
        original: original.into(),
        base,
        movie,
    });
    drop(kept);
    note_exported(&exported);
    tracing::info!(
        bytes = movie.len(),
        "prompts: the icon movie carries every look, for the prompts to follow the last device used"
    );
    movie
}

/// Keeps the copies served of the movie at `memory` when it is the icon
/// movie (one per look of [`styles`] that could be drawn, and the title's
/// own), and forgets what the store kept under its tag before.
///
/// # Safety
///
/// `memory` names bytes the title holds readable for this call.
unsafe fn keep(memory: &InMemory) {
    // SAFETY: forwarded from the caller.
    let original = unsafe { copy_of(memory) };
    let fonts = OnceCell::new();
    let mut served: Vec<(Option<Style>, &'static [u8])> = Vec::new();
    if let Some(original) = &original {
        let mut redrawn: Vec<(Style, &'static [u8])> = Vec::new();
        for &style in styles() {
            match self::redrawn(original, style, &fonts) {
                Ok(Some(copy)) => redrawn.push((style, copy)),
                Ok(None) => {}
                // No other style makes it the icon movie.
                Err(NotIconMovie) => break,
            }
        }
        if let [(Style::KeyCaps, movie)] = redrawn.as_slice() && mandy_icons(original).is_some() {
            served.push((Some(Style::KeyCaps), *movie));
            served.push((None, *movie));
        } else if !redrawn.is_empty() {
            let own: &'static [u8] = own_movie(original);
            let mut looks: Vec<(Option<Style>, &'static [u8])> = vec![(None, own)];
            looks.extend(redrawn.iter().map(|&(style, movie)| (Some(style), movie)));
            let driving = OnceCell::new();
            for &(base, base_movie) in &looks {
                served.push((base, combined(original, base, base_movie, &looks, &driving, &fonts)));
            }
        }
    }
    let mut kept = kept();
    kept.stored.retain(|stored| stored.tag != memory.tag);
    if served.is_empty() {
        return;
    }
    if kept.stored.len() >= MOST_STORED {
        kept.stored.remove(0);
    }
    kept.stored.push(Stored {
        tag: memory.tag.to_owned(),
        address: memory.address,
        len: memory.len,
        served,
    });
}

/// The title's own icon movie, kept for as long as it runs: once for each
/// distinct movie.
fn own_movie(original: &[u8]) -> &'static [u8] {
    static OWN: Mutex<Vec<&'static [u8]>> = Mutex::new(Vec::new());
    let mut own = OWN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(&movie) = own.iter().find(|&&movie| movie == original) {
        return movie;
    }
    let movie: &'static [u8] = Box::leak(original.into());
    if own.len() < MOST_DRAWN {
        own.push(movie);
    }
    movie
}

/// The copies served of the movie the store keeps at `memory`, one per look
/// of its own icon classes.
fn served(memory: &InMemory) -> Option<Vec<(Option<Style>, &'static [u8])>> {
    kept()
        .stored
        .iter()
        .find(|stored| {
            stored.tag == memory.tag && stored.address == memory.address && stored.len == memory.len
        })
        .map(|stored| stored.served.clone())
}

/// Answers a movie that loads the icon movie by name with our copy whose
/// own icon classes show the look picked now (the title's Xbox pictures
/// when the look picked was not drawn).
fn serve(title: &Title, out: *mut UiString, name: UiString, memory: &InMemory) {
    let Some(copies) = served(memory) else {
        return;
    };
    let picked = pick();
    let Some(&(style, movie)) = copies
        .iter()
        .find(|(base, _)| *base == picked)
        .or_else(|| copies.iter().find(|(base, _)| base.is_none()))
    else {
        return;
    };
    // SAFETY: the name in the caller's record, owned by the caller.
    let Some(text) =
        unsafe { UiText::read(name) }.and_then(|name| address_text(movie, name.as_str()))
    else {
        return;
    };
    // SAFETY: the title's own string assignment on the answer string, the
    // way the title's function has just assigned it; the text is copied.
    unsafe { (title.assign_string)(out, text.as_ptr()) };
    log_choice(style);
}

/// The title's movie address function, with the icon movie's address
/// replaced by our copy's.
///
/// The UI runtime calls it from any thread that loads a movie. It takes the
/// [`KEPT`] lock to look up or change an entry, and redraws a movie the
/// store hands over outside it.
extern "system" fn movie_address(this: *mut c_void, out: *mut UiString, location: *const Location) {
    let Some(title) = TITLE.get() else {
        return;
    };
    // SAFETY: the title's own function with the title's own arguments.
    unsafe { (title.build_address)(this, out, location) };
    if out.is_null() || location.is_null() {
        return;
    }
    // SAFETY: the caller's record and its answer string, which the caller
    // owns for this call.
    let (Location { kind, name }, answer) =
        unsafe { (location.read_unaligned(), out.read_unaligned()) };
    let Ok(request) = Request::try_from(kind) else {
        return;
    };
    // SAFETY: the answer the title has just assigned, owned by the caller.
    let Some(answer) = (unsafe { UiText::read(answer) }) else {
        return;
    };
    let Some(memory) = InMemory::parse(answer.as_str()) else {
        return;
    };
    match request {
        // SAFETY: the store has just read the movie into the bytes it names.
        Request::HandedOver => unsafe { keep(&memory) },
        Request::LoadedByAMovie => serve(title, out, name, &memory),
    }
}

/// Which icon numbers each look ([`look_index`]) is exported under in every
/// icon movie served, as bits; none until one is made.
static EXPORTED: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

fn look_index(style: Option<Style>) -> usize {
    match style {
        None => 0,
        Some(Style::KeyCaps) => 1,
        Some(Style::PlayStation) => 2,
    }
}

fn note_exported(exported: &[Exported]) {
    for look in exported {
        EXPORTED[look_index(look.style)].fetch_or(look.numbers, Ordering::Relaxed);
    }
}

/// The live class name of each icon number, made once.
fn live_names() -> &'static [Box<[u8]>] {
    static NAMES: OnceLock<Vec<Box<[u8]>>> = OnceLock::new();
    NAMES.get_or_init(|| {
        (0..u64::BITS)
            .map(|number| icon_class(LIVE_PLATFORM, number).into_boxed_slice())
            .collect()
    })
}

/// The class to look up in place of `name`: an icon class of the title's
/// becomes that icon's live class, which shows every look, when every icon
/// movie served exports it; the live icons' probe becomes the marker of the
/// look picked now.
static ITEM_WHEEL: OnceLock<fn() -> bool> = OnceLock::new();

pub fn set_item_wheel_detector(detect: fn() -> bool) {
    let _ = ITEM_WHEEL.set(detect);
}

static RADIO_MENU: OnceLock<fn() -> bool> = OnceLock::new();

/// While `detect` says the vehicle / radio menu is held, its up / down
/// prompt (the right stick's up and down, icon 27) shows W / S (icon 18).
pub fn set_radio_menu_detector(detect: fn() -> bool) {
    let _ = RADIO_MENU.set(detect);
}

static DRIVING: OnceLock<fn() -> bool> = OnceLock::new();

/// While `detect` says the player drives (in the world), D-Pad Left's prompt
/// (icon 6, the vehicle menu's) shows its key, Alt (icon 59).
pub fn set_driving_detector(detect: fn() -> bool) {
    let _ = DRIVING.set(detect);
}

static SEAT_PROMPTS: OnceLock<fn() -> u8> = OnceLock::new();

/// What presses the triggers and buttons where the player sits now
/// ([`SEAT_DRIVE_TRIGGERS`], [`SEAT_AIRCRAFT`], [`SEAT_BIKE_BOOST`] bits):
/// the prompts show those keys instead of the on-foot ones.
pub fn set_seat_detector(detect: fn() -> u8) {
    let _ = SEAT_PROMPTS.set(detect);
}

/// At the wheel (not the cinematic camera, not the item wheel): W / S press
/// RT / LT (gas / brake); the mouse buttons do not.
pub const SEAT_DRIVE_TRIGGERS: u8 = 1;
/// Piloting (VODKA 0.7.0 flight keys): W / S = RT / LT, Space = RB, Q / E = X / B.
pub const SEAT_AIRCRAFT: u8 = 2;
/// On a motorbike / moped: RMB presses LS (boost), Shift does not.
pub const SEAT_BIKE_BOOST: u8 = 4;
/// At the wheel of an arm machine (`ArmVehicles`: excavator, bulldozer,
/// forklift...): the lean keys, Shift / X, move its arm (LS up / down).
pub const SEAT_ARM: u8 = 8;

/// What decides the icon a prompt shows now.
#[derive(Clone, Copy, Default)]
struct Context {
    item_wheel: bool,
    radio_menu: bool,
    driving: bool,
    seat: u8,
}

/// The icon to show in place of `number` for the keys that press it now:
/// `None` to keep it. The icons named are the key-cap movie's
/// (`mandy-icons/keyboard.gfx`): 12 W, 13 S, 16 Shift, 18 W / S, 30 Space,
/// 34 Q, 35 RMB, 36 E, 37 LMB, 59 Alt.
fn move_keys_icon(number: u64, ctx: Context) -> Option<u64> {
    let seat = |bit: u8| ctx.seat & bit != 0;
    match number {
        // The item wheel at the wheel: W / S are RT / LT there (gas / brake).
        35 if ctx.item_wheel => Some(13),
        37 if ctx.item_wheel => Some(12),
        // The radio menu's own section picker takes icon 27 as its movie
        // loads (no lookup); `keyboard.gfx` draws 27 as W / S for it.
        27 if ctx.radio_menu => Some(18),
        // Flying (0.7.0): throttle W / S, fire Space, yaw Q / E.
        37 if seat(SEAT_AIRCRAFT) => Some(12),
        35 if seat(SEAT_AIRCRAFT) => Some(13),
        36 if seat(SEAT_AIRCRAFT) => Some(30),
        32 if seat(SEAT_AIRCRAFT) => Some(34),
        31 if seat(SEAT_AIRCRAFT) => Some(36),
        // Driving: gas W, brake S.
        37 if seat(SEAT_DRIVE_TRIGGERS) => Some(12),
        35 if seat(SEAT_DRIVE_TRIGGERS) => Some(13),
        // A motorbike's boost (LS) is RMB.
        16 if seat(SEAT_BIKE_BOOST) => Some(35),
        // An arm machine's boom / blade / forks (LS up / down): Shift over X
        // (`keyboard.gfx` icon 40, drawn for it).
        18 if seat(SEAT_ARM) => Some(40),
        6 if ctx.driving => Some(59),
        _ => None,
    }
}

/// Appends each icon lookup (number and the menus' states), once per
/// combination, to `prompt-icons.log` beside `vodka.exe` (to find which icon
/// a menu asks for).
fn log_icon_lookup(name: &[u8]) {
    if !diag_enabled() {
        return;
    }
    use std::sync::Mutex;
    static SEEN: Mutex<Vec<(u64, u8)>> = Mutex::new(Vec::new());
    let Some(number) = name.strip_prefix(ICON_CLASS).and_then(|_| icon_number(name)) else { return };
    let flags = u8::from(ITEM_WHEEL.get().is_some_and(|d| d()))
        | u8::from(RADIO_MENU.get().is_some_and(|d| d())) << 1
        | u8::from(DRIVING.get().is_some_and(|d| d())) << 2
        | u8::from(pick() == Some(Style::KeyCaps)) << 3
        | SEAT_PROMPTS.get().map_or(0, |d| d()) << 4;
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.len() >= 400 || seen.contains(&(u64::from(number), flags)) {
        return;
    }
    seen.push((u64::from(number), flags));
    drop(seen);
    let Some(path) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("prompt-icons.log"))) else { return };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        use std::io::Write;
        let _ = writeln!(
            f,
            "icon {number} item_wheel={} radio={} driving={} keycaps={} seat={}",
            flags & 1, (flags >> 1) & 1, (flags >> 2) & 1, (flags >> 3) & 1, flags >> 4
        );
    }
}

/// Each lookup of the up / down and trigger icons (the swapped ones), with
/// the name asked in its place and whether the movie had it, to
/// `prompt-icons.log` (at most 300 lines a run).
fn diag_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LARP_KBM_DIAG").is_some_and(|v| v == "1"))
}

fn log_swap(name: &[u8], alternate: &[u8], found: bool) {
    if !diag_enabled() {
        return;
    }
    static LINES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let Some(number) = name.strip_prefix(ICON_CLASS).and_then(|_| icon_number(name)) else { return };
    if ![6, 12, 13, 16, 18, 25, 26, 27, 31, 32, 34, 35, 36, 37].contains(&number) || LINES.fetch_add(1, Ordering::Relaxed) >= 300 {
        return;
    }
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() % 10_000_000);
    let Some(path) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("prompt-icons.log"))) else { return };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        use std::io::Write;
        let _ = writeln!(
            f,
            "{ms} swap {} -> {} found={found} radio={}",
            String::from_utf8_lossy(name),
            String::from_utf8_lossy(alternate),
            u8::from(RADIO_MENU.get().is_some_and(|d| d()))
        );
    }
}

fn item_wheel_key_class(name: &[u8]) -> Option<&'static [u8]> {
    log_icon_lookup(name);
    if pick() != Some(Style::KeyCaps) { return None; }
    name.strip_prefix(ICON_CLASS)?;
    let shown = move_keys_icon(
        u64::from(icon_number(name)?),
        Context {
            item_wheel: ITEM_WHEEL.get().is_some_and(|detect| detect()),
            radio_menu: RADIO_MENU.get().is_some_and(|detect| detect()),
            driving: DRIVING.get().is_some_and(|detect| detect()),
            seat: SEAT_PROMPTS.get().map_or(0, |detect| detect()),
        },
    )?;
    const SHOWN: [u64; 11] = [12, 13, 16, 18, 30, 34, 35, 36, 37, 40, 59];
    static NAMES: OnceLock<[Box<[u8]>; 11]> = OnceLock::new();
    let names = NAMES.get_or_init(|| SHOWN.map(|n| {
        let mut name = ICON_CLASS.to_vec();
        name.extend(n.to_string().as_bytes());
        name.into_boxed_slice()
    }));
    Some(&names[SHOWN.iter().position(|&n| n == shown)?])
}

fn redirected(name: &[u8]) -> Option<&'static [u8]> {
    if name == LOOK_PROBE {
        return Some(LOOK_MARKERS[look_index(pick())]);
    }
    if let Some(number) = super::cap_number(name) {
        let marker = match pick() {
            Some(Style::KeyCaps) => super::KeyCapLayout(super::KEY_CAPS.load(Ordering::Relaxed)).marker(number),
            controller => look_index(controller),
        };
        return Some(LOOK_MARKERS[marker]);
    }
    name.strip_prefix(ICON_CLASS)?;
    let number = icon_number(name).filter(|&number| number < u64::BITS)?;
    let exported = EXPORTED.iter().fold(0, |all, look| all | look.load(Ordering::Relaxed));
    if exported & (1 << number) == 0 {
        return None;
    }
    live_names().get(usize::try_from(number).ok()?).map(|name| &**name)
}

/// `ApplicationDomain.getDefinition` as it was.
static CLASS_LOOKUP: AtomicUsize = AtomicUsize::new(0);

type ClassLookup = unsafe extern "system" fn(usize, usize, *mut u32, *const u8, u32);

/// A UI runtime value, as the lookup answers: its kind in the low 5 bits of
/// the first word, an object's pointer at +0x10.
const VALUE_KIND_MASK: u32 = 0x1F;
const VALUE_OBJECT: u32 = 0xC;
const VALUE_OBJECT_OFFSET_WORDS: usize = 4;

/// Whether the lookup's answer at `out` is a class it found: an object
/// with a pointer. Anything else (a null object, another kind of value)
/// counts as not found.
///
/// # Safety
/// `out` is null or points at a value of at least
/// `VALUE_OBJECT_OFFSET_WORDS + 2` words.
unsafe fn holds_object(out: *const u32) -> bool {
    !out.is_null()
        // SAFETY: a value of the caller's, readable as above.
        && unsafe {
            *out & VALUE_KIND_MASK == VALUE_OBJECT
                && out.add(VALUE_OBJECT_OFFSET_WORDS).cast::<usize>().read_unaligned() != 0
        }
}

/// In place of the UI runtime's `ApplicationDomain.getDefinition(name)`:
/// an icon class of the title's is looked up as the look picked now
/// ([`redirected`]); the title's own name when that lookup does not answer
/// with a class ([`holds_object`]), as for a movie we did not serve.
unsafe extern "system" fn class_lookup(vm: usize, domain: usize, out: *mut u32, name: *const u8, len: u32) {
    // SAFETY: the function as it was, same signature.
    let original: ClassLookup = unsafe { std::mem::transmute(CLASS_LOOKUP.load(Ordering::Acquire)) };
    let asked = (!out.is_null() && !name.is_null() && len > 0 && len <= 256)
        // SAFETY: the caller's string data, `len` bytes long, alive for the call.
        .then(|| unsafe { std::slice::from_raw_parts(name, len as usize) });
    if let Some(alternate) = asked.and_then(|name| item_wheel_key_class(name).or_else(|| redirected(name))) {
        // SAFETY: the title's arguments, with a name of ours that lives as
        // long as the process.
        unsafe { original(vm, domain, out, alternate.as_ptr(), alternate.len() as u32) };
        // SAFETY: `out` is not null, and the lookup has just written its
        // answer value there.
        let found = unsafe { holds_object(out) };
        if let Some(name) = asked {
            log_swap(name, alternate, found);
        }
        if found {
            return;
        }
    } else if let Some(name) = asked {
        log_swap(name, b"-", false);
    }
    // SAFETY: the title's own call.
    unsafe { original(vm, domain, out, name, len) }
}

#[cfg(test)]
mod move_keys_tests {
    use super::{Context, move_keys_icon};

    #[test]
    fn the_radio_menu_shows_w_s_for_its_up_down_and_the_item_wheel_its_triggers() {
        let c = |item_wheel, radio_menu, driving| Context { item_wheel, radio_menu, driving, seat: 0 };
        assert_eq!(move_keys_icon(27, c(false, true, false)), Some(18));
        assert_eq!(move_keys_icon(27, c(true, false, true)), None);
        assert_eq!(move_keys_icon(26, c(false, true, false)), None);
        assert_eq!(move_keys_icon(26, c(false, false, true)), None);
        assert_eq!(move_keys_icon(25, c(false, true, true)), None);
        // The item wheel's LT is S (brake), its RT W (gas), as eval_pad presses them.
        assert_eq!(move_keys_icon(35, c(true, false, false)), Some(13));
        assert_eq!(move_keys_icon(37, c(true, true, false)), Some(12));
        assert_eq!(move_keys_icon(35, c(false, true, false)), None);
        // D-Pad Left: Alt (59) driving, its own key (X) on foot.
        assert_eq!(move_keys_icon(6, c(false, false, true)), Some(59));
        assert_eq!(move_keys_icon(6, c(false, false, false)), None);
        assert_eq!(move_keys_icon(25, c(false, false, true)), None);
    }

    #[test]
    fn each_seat_shows_the_keys_that_press_its_controls() {
        use super::{SEAT_AIRCRAFT, SEAT_ARM, SEAT_BIKE_BOOST, SEAT_DRIVE_TRIGGERS};
        let seat = |seat| Context { seat, ..Context::default() };
        // Flying: RT W, LT S, RB Space, X Q, B E; LB and the gear (LS) keep their own caps.
        let air = seat(SEAT_AIRCRAFT);
        let shown: Vec<_> = [37, 35, 36, 34, 32, 31, 16].iter().map(|&n| move_keys_icon(n, air)).collect();
        assert_eq!(shown, [Some(12), Some(13), Some(30), None, Some(34), Some(36), None]);
        // Driving: RT W, LT S; on foot the mouse buttons stay.
        assert_eq!(move_keys_icon(37, seat(SEAT_DRIVE_TRIGGERS)), Some(12));
        assert_eq!(move_keys_icon(35, seat(SEAT_DRIVE_TRIGGERS)), Some(13));
        assert_eq!(move_keys_icon(37, seat(0)), None);
        assert_eq!(move_keys_icon(36, seat(SEAT_DRIVE_TRIGGERS)), None);
        // A motorbike's boost (LS) is RMB; a car's horn stays Shift.
        assert_eq!(move_keys_icon(16, seat(SEAT_DRIVE_TRIGGERS | SEAT_BIKE_BOOST)), Some(35));
        assert_eq!(move_keys_icon(16, seat(SEAT_DRIVE_TRIGGERS)), None);
        // An arm machine: the boom's up / down shows Shift over X; other cars keep W / S.
        assert_eq!(move_keys_icon(18, seat(SEAT_DRIVE_TRIGGERS | SEAT_ARM)), Some(40));
        assert_eq!(move_keys_icon(18, seat(SEAT_DRIVE_TRIGGERS)), None);
        assert_eq!(move_keys_icon(37, seat(SEAT_DRIVE_TRIGGERS | SEAT_ARM)), Some(12));
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::{CStr, c_char, c_void};
    use std::sync::Mutex;

    use std::sync::atomic::{AtomicU8, Ordering};

    use super::super::playstation::tests::title_like;
    use super::super::{ICON_CLASS, LIVE_PLATFORM, LOOK_MARKERS, LOOK_PROBE, Style, icon_class};
    use super::{
        CLASS_LOOKUP, EXPORTED, VALUE_OBJECT, VALUE_OBJECT_OFFSET_WORDS, class_lookup, holds_object,
        redirected,
        CHOICE, Choice, InMemory, LARGEST_MOVIE_BYTES, Location, Request, TEXT_BUFFER_BYTES,
        TITLE, Title, UiString, UiText, address_text, movie_address,
    };

    /// A UI runtime string block: twelve bytes of header, then the text and
    /// its NUL, in words so that it is aligned like the title's.
    fn block(text: &[u8]) -> Vec<u64> {
        let mut bytes = vec![0u8; 12];
        bytes.extend(text);
        bytes.push(0);
        bytes.resize(bytes.len().next_multiple_of(8), 0);
        let (words, _) = bytes.as_chunks::<8>();
        words.iter().map(|word| u64::from_le_bytes(*word)).collect()
    }

    fn string(block: &[u64]) -> UiString {
        UiString(block.as_ptr().addr())
    }

    #[test]
    fn an_address_in_memory_gives_its_address_length_and_tag() {
        assert_eq!(
            InMemory::parse("memory:$00000000DEADBEEF,300,0:tag-one"),
            Some(InMemory {
                address: 0xDEAD_BEEF,
                len: 300,
                tag: "tag-one",
            })
        );
    }

    #[test]
    fn other_addresses_are_not_in_memory() {
        for text in [
            "disk:/our/movie",
            "memory:$0000000000000000,10,0:tag",
            "memory:$00000000DEADBEEF,0,0:tag",
            "memory:$00000000DEADBEEF,7,0:tag",
            "memory:$00000000DEADBEEF,ten,0:tag",
            "memory:$00000000DEADBEEF,10,0",
            "memory:$XYZ,10,0:tag",
        ] {
            assert_eq!(InMemory::parse(text), None, "{text}");
        }
        let too_large = format!("memory:$00000000DEADBEEF,{},0:tag", LARGEST_MOVIE_BYTES + 1);
        assert_eq!(InMemory::parse(&too_large), None);
        assert!(InMemory::parse("memory:$00000000DEADBEEF,8,0:tag").is_some());
    }

    #[test]
    fn our_address_text_parses_back_to_our_movie() {
        let movie = [1u8; 9];

        let text = address_text(&movie, "our.movie").unwrap();

        assert_eq!(
            InMemory::parse(text.to_str().unwrap()),
            Some(InMemory {
                address: movie.as_ptr().addr(),
                len: 9,
                tag: "darner:our.movie",
            })
        );
    }

    #[test]
    fn a_string_gives_its_text_whatever_its_flag_bits() {
        let block = block(b"memory:$1,2,0:tag");

        // SAFETY: the block is ours and ends in a NUL.
        let read = unsafe { UiText::read(UiString(block.as_ptr().addr() | 2)) };

        assert_eq!(read.as_ref().map(UiText::as_str), Some("memory:$1,2,0:tag"));
    }

    #[test]
    fn a_null_an_empty_an_overlong_or_a_wrapping_string_gives_nothing() {
        let empty = block(b"");
        let longest = block(&[b'a'; TEXT_BUFFER_BYTES - 1]);
        let overlong = block(&[b'a'; TEXT_BUFFER_BYTES]);

        // SAFETY: a null string and one whose text would start past the end
        // of the address space are not read; the blocks are ours, end in a
        // NUL and are read no further than it.
        let read = unsafe {
            [
                UiText::read(UiString(1)).is_some(),
                UiText::read(UiString(usize::MAX)).is_some(),
                UiText::read(string(&empty)).is_some(),
                UiText::read(string(&longest)).is_some(),
                UiText::read(string(&overlong)).is_some(),
            ]
        };

        assert_eq!(read, [false, false, false, true, false]);
    }

    #[test]
    fn only_two_kinds_of_request_are_acted_on() {
        assert_eq!(Request::try_from(0), Ok(Request::HandedOver));
        assert_eq!(Request::try_from(3), Ok(Request::LoadedByAMovie));
        for kind in [1, 2, 4, u32::MAX] {
            assert_eq!(Request::try_from(kind), Err(kind));
        }
    }

    /// A stand-in for the title's function: the answer is the string its
    /// first argument names.
    unsafe extern "system" fn build_address(
        this: *mut c_void,
        out: *mut UiString,
        _: *const Location,
    ) {
        // SAFETY: the test passes a live answer slot.
        unsafe { out.write(UiString(this.addr())) };
    }

    static ASSIGNED: Mutex<Vec<String>> = Mutex::new(Vec::new());

    /// A stand-in for the title's string assignment: it records the text.
    unsafe extern "system" fn assign_string(_: *mut UiString, text: *const c_char) {
        // SAFETY: the hook passes NUL-terminated text.
        let text = unsafe { CStr::from_ptr(text) }.to_str().unwrap().to_owned();
        ASSIGNED.lock().unwrap().push(text);
    }

    /// Asks the hook as the UI runtime would: `kind` of request, the name
    /// `name` names, and the store's answer `answer` names. Returns the
    /// texts the hook assigned.
    fn ask(kind: u32, name: &[u64], answer: &[u64]) -> Vec<String> {
        let location = Location {
            kind,
            name: string(name),
        };
        let mut out = UiString(0);
        movie_address(
            answer.as_ptr().cast_mut().cast(),
            &raw mut out,
            &raw const location,
        );
        assert_eq!(out.0, answer.as_ptr().addr());
        std::mem::take(&mut *ASSIGNED.lock().unwrap())
    }

    fn in_memory(movie: &[u8], tag: &str) -> Vec<u64> {
        block(
            format!(
                "memory:${:016X},{},0:{tag}",
                movie.as_ptr().addr(),
                movie.len()
            )
            .as_bytes(),
        )
    }

    /// What the test's pick gives: 0 the title's own, 1 key caps, 2
    /// PlayStation symbols.
    static WANTED: AtomicU8 = AtomicU8::new(1);

    fn want(style: Option<Style>) {
        let code = match style {
            None => 0,
            Some(Style::KeyCaps) => 1,
            Some(Style::PlayStation) => 2,
        };
        WANTED.store(code, Ordering::Relaxed);
    }

    #[test]
    fn a_movie_loaded_by_name_is_answered_with_the_redrawn_copy_of_what_the_store_holds() {
        assert!(
            TITLE
                .set(Title {
                    build_address,
                    assign_string,
                })
                .is_ok()
        );
        assert!(
            CHOICE
                .set(Choice {
                    styles: vec![Style::KeyCaps, Style::PlayStation],
                    pick: Box::new(|| match WANTED.load(Ordering::Relaxed) {
                        1 => Some(Style::KeyCaps),
                        2 => Some(Style::PlayStation),
                        _ => None,
                    }),
                })
                .is_ok()
        );
        let name = block(b"our.movie");
        // Drawn like the title's, so that both styles can redraw it.
        let icons = title_like();
        let again = icons.clone();
        let other = [&b"GFX\x0b"[..], &13u32.to_le_bytes(), &[0; 5]].concat();
        let (one, two) = (in_memory(&icons, "tag-one"), in_memory(&again, "tag-two"));

        // Nothing is kept yet: the title's answer stands.
        assert_eq!(ask(3, &name, &one), [""; 0]);

        assert_eq!(ask(0, &name, &one), [""; 0]);
        let served = ask(3, &name, &one);
        assert_eq!(served.len(), 1);
        let ours = InMemory::parse(&served[0]).unwrap();
        assert_eq!(ours.tag, "darner:our.movie");
        assert_ne!(ours.address, icons.as_ptr().addr());
        // Only a movie loaded by a movie is answered with the copy.
        assert_eq!(ask(2, &name, &one), [""; 0]);

        // The same movie under another tag shares the copy.
        assert_eq!(ask(0, &name, &two), [""; 0]);
        assert_eq!(ask(3, &name, &two), served);

        // The tag at another address is not the movie the copy was made of.
        let moved = in_memory(&again, "tag-one");
        assert_eq!(ask(3, &name, &moved), [""; 0]);

        // Another movie handed over under the tag ends the copy's use there.
        let replaced = in_memory(&other, "tag-one");
        assert_eq!(ask(0, &name, &replaced), [""; 0]);
        assert_eq!(ask(3, &name, &one), [""; 0]);
        assert_eq!(ask(3, &name, &two), served);

        // The style is picked again on every load: the last device used
        // changes what the next load shows.
        want(Some(Style::PlayStation));
        let symbols = ask(3, &name, &two);
        assert_eq!(symbols.len(), 1);
        assert_ne!(symbols, served);
        assert_eq!(InMemory::parse(&symbols[0]).unwrap().tag, "darner:our.movie");
        // The title's own Xbox pictures are served as our copy too, so that
        // it carries every look's alternate classes.
        want(None);
        let xbox = ask(3, &name, &two);
        assert_eq!(xbox.len(), 1);
        assert_ne!(xbox, served);
        assert_ne!(xbox, symbols);
        want(Some(Style::KeyCaps));
        assert_eq!(ask(3, &name, &two), served);
        want(Some(Style::PlayStation));
        assert_eq!(ask(3, &name, &two), symbols, "each style is drawn once");

        // Every served copy exports each look's icons, and an icon's class
        // is looked up as its live class, which shows the look picked now:
        // the probe the live icons ask each frame names that look's marker.
        let exported = EXPORTED.each_ref().map(|look| look.load(Ordering::Relaxed));
        assert!(exported.iter().all(|&numbers| numbers != 0), "{exported:x?}");
        let number = exported[1].trailing_zeros();
        let class = [ICON_CLASS, number.to_string().as_bytes()].concat();
        let live = icon_class(LIVE_PLATFORM, number);
        assert_eq!(redirected(&class).map(<[u8]>::to_vec), Some(live));
        want(Some(Style::PlayStation));
        assert_eq!(redirected(LOOK_PROBE), Some(LOOK_MARKERS[2]));
        want(Some(Style::KeyCaps));
        assert_eq!(redirected(LOOK_PROBE), Some(LOOK_MARKERS[1]));
        want(None);
        assert_eq!(redirected(LOOK_PROBE), Some(LOOK_MARKERS[0]));
        // Other classes, and icons no copy exports, are looked up as asked.
        assert_eq!(redirected(b"platform_xbsx.input_icons.Main"), None);
        assert_eq!(redirected(b"rockstar.input_icons.InputIconV2"), None);
        let all = exported.iter().fold(0, |all, &look| all | look);
        let missing = (0..u64::BITS).find(|&n| all & (1 << n) == 0).unwrap();
        assert_eq!(redirected(&[ICON_CLASS, missing.to_string().as_bytes()].concat()), None);
    }

    /// What the stand-in lookup answers for a name of ours.
    static ALTERNATE_ANSWER: AtomicU8 = AtomicU8::new(0);
    /// The names the stand-in lookup was asked, in order.
    static ASKED: Mutex<Vec<Vec<u8>>> = Mutex::new(Vec::new());
    /// The object the stand-in answers for the title's own name.
    const TITLES_CLASS: usize = 0x7171;
    /// The object it answers for a name of ours that is found.
    const OUR_CLASS: usize = 0x0042;

    /// A value as the lookup writes it: its kind in the first word, an
    /// object's pointer at `VALUE_OBJECT_OFFSET_WORDS`.
    fn value(kind: u32, object: usize) -> [u32; 8] {
        let mut words = [0u32; 8];
        words[0] = kind;
        let pointer = object.to_le_bytes();
        for (word, bytes) in words[VALUE_OBJECT_OFFSET_WORDS..].iter_mut().zip(pointer.chunks(4)) {
            *word = u32::from_le_bytes(bytes.try_into().unwrap());
        }
        words
    }

    /// Stands in for the title's lookup: the title's own names are found;
    /// a name of ours gets [`ALTERNATE_ANSWER`] (0 found, 1 a null object,
    /// 2 a value of another kind).
    unsafe extern "system" fn stand_in(_vm: usize, _domain: usize, out: *mut u32, name: *const u8, len: u32) {
        // SAFETY: the name the hook passes, `len` bytes long.
        let name = unsafe { std::slice::from_raw_parts(name, len as usize) }.to_vec();
        let ours = LOOK_MARKERS.contains(&&*name);
        ASKED.lock().unwrap().push(name);
        let answer = match (ours, ALTERNATE_ANSWER.load(Ordering::Relaxed)) {
            (false, _) => value(VALUE_OBJECT, TITLES_CLASS),
            (true, 0) => value(VALUE_OBJECT, OUR_CLASS),
            (true, 1) => value(VALUE_OBJECT, 0),
            (true, _) => value(0, 0),
        };
        // SAFETY: the test's answer buffer, as long as `answer`.
        unsafe { std::ptr::copy_nonoverlapping(answer.as_ptr(), out, answer.len()) };
    }

    #[test]
    fn a_lookup_of_ours_that_finds_no_class_falls_back_to_the_titles_name() {
        CLASS_LOOKUP.store(stand_in as *const () as usize, Ordering::Release);
        // The live icons' probe is always looked up as a name of ours.
        let asked = LOOK_PROBE;
        let object = |out: &[u32; 8]| {
            let mut pointer = [0u8; 8];
            for (bytes, word) in pointer.chunks_mut(4).zip(&out[VALUE_OBJECT_OFFSET_WORDS..]) {
                bytes.copy_from_slice(&word.to_le_bytes());
            }
            usize::from_le_bytes(pointer)
        };
        for (answer, expected, calls) in [(0, OUR_CLASS, 1), (1, TITLES_CLASS, 2), (2, TITLES_CLASS, 2)] {
            ALTERNATE_ANSWER.store(answer, Ordering::Relaxed);
            ASKED.lock().unwrap().clear();
            let mut out = [0u32; 8];
            // SAFETY: a value buffer of eight words and a name of `asked.len()` bytes.
            unsafe { class_lookup(0, 0, out.as_mut_ptr(), asked.as_ptr(), asked.len() as u32) };
            let names = ASKED.lock().unwrap().clone();
            assert_eq!(names.len(), calls, "answer {answer}: {names:?}");
            assert!(LOOK_MARKERS.contains(&&*names[0]), "ours is asked first");
            if calls == 2 {
                assert_eq!(names[1], asked, "then the title's own name");
            }
            assert_eq!(object(&out), expected, "answer {answer}");
        }
    }

    #[test]
    fn only_an_object_with_a_pointer_counts_as_a_found_class() {
        // SAFETY: null, or values of eight words.
        unsafe {
            assert!(!holds_object(std::ptr::null()));
            assert!(holds_object(value(VALUE_OBJECT, OUR_CLASS).as_ptr()));
            assert!(!holds_object(value(VALUE_OBJECT, 0).as_ptr()));
            assert!(!holds_object(value(0, OUR_CLASS).as_ptr()));
            assert!(!holds_object(value(VALUE_OBJECT | 0x20, 0).as_ptr()));
        }
    }
}
