//! D3D12.X on host D3D12.
//!
//! D3D12.X records commands from code inlined into the title, which writes
//! packets into the command list while its put pointer is below a limit and
//! calls the list's method otherwise. Our lists keep the limits at zero, so
//! every command arrives here as a call, to be run on host D3D12. The
//! title's GPU addresses are CPU addresses (console memory is unified).
//!
//! [`device`] is the device object titles create, [`dxgi`] its adapter side,
//! [`resource`] heaps and resources, [`fence`] fences, [`queue`] command
//! queues, [`list`] command allocators and lists, [`descriptor`]
//! descriptor heaps, [`root`] root signatures, [`query`] query heaps,
//! [`signature`] command signatures, [`pipeline`] pipeline states,
//! [`frame`] frame pacing, [`object`] what all console graphics objects
//! share, [`console`] which console model the title sees. Planned:
//! `present` (swap chain).

mod submitzones;
mod speedometer;
mod submitahead;
pub mod framewaits;
#[cfg(feature = "aftermath")]
mod aftermath;
mod allocators;
mod askwhy;
mod texheap;
mod barriers;
mod byteviews;
mod cullfirst;
pub mod nvprofile;
mod pix;
mod made;
mod heaps;
mod refill;
mod sparse;
pub mod cardmem;
mod hostmem;
mod poolheap;
mod ownedslab;
pub mod heapfeed;
/// What ends the host's render passes, counted.
#[cfg(feature = "diagnostics")]
mod passes;
pub mod pager;
pub mod pieces;
/// Streamed mip levels on the card, under handles (in the title's memory's place).
pub mod mips;
mod detile_gpu;
mod bufobj;
/// The title's freed view slots, held back from its pool while lists in flight can name them.
pub mod slotfree;
/// Diagnostics: what each host descriptor shows, and those that show a destroyed object.
mod shows;
/// Diagnostics: the slots a material's texture-index table names, by what each names.
#[cfg(feature = "diagnostics")]
pub mod tableslots;
pub mod bvh;
pub mod dlss;
pub mod dlssfg;
pub mod framewarp;
pub mod rr;
pub(crate) mod mip_bias;
pub mod ffx;
pub mod fsr;
pub mod xess;
pub mod xefg;
mod fsrfg;
pub mod capture;
pub mod console;
pub mod copyback;
#[cfg(feature = "diagnostics")]
mod constcheck;
#[cfg(feature = "diagnostics")]
pub mod passrec;
#[cfg(feature = "diagnostics")]
mod copystat;
/// The diagnostics build's counting allocator, for the binary to wrap its
/// own in.
#[cfg(feature = "diagnostics")]
pub use copystat::Counting;
pub mod descriptor;
pub mod device;
mod draw;
mod drivercache;
pub mod dxgi;
pub mod fence;
pub mod frame;
pub mod hdr;
mod finals;
pub mod cardzones;
mod fillclose;
mod formatviews;
mod halves;
mod host;
mod indirect;
pub mod list;
#[cfg(feature = "diagnostics")]
mod loopreport;
pub mod object;
pub mod overlay;
mod perf_flags;
pub mod pipeline;
mod primitive;
pub mod query;
pub mod queue;
mod queues;
pub mod reflex;
pub mod streamline;
pub mod regions;
mod residency;
pub mod resource;
pub mod root;
pub mod rootsize;
mod renderopt;
mod rt;
mod sampler;
pub mod shader_cache;
pub mod shader_replace;
pub mod sharpen;
mod memory;
mod shadow;
mod safecopy;
mod staging;
#[cfg(feature = "diagnostics")]
mod nullviews;
#[cfg(feature = "diagnostics")]
mod skinstat;
pub mod signature;
pub mod texevents;
#[cfg(feature = "diagnostics")]
mod pickwatch;
#[cfg(feature = "diagnostics")]
mod texlevels;
mod texture;
mod titleviews;
mod planes;
mod stall;
#[cfg(feature = "diagnostics")]
pub use stall::ticks;
pub mod streamed;
pub mod tablefill;
mod vmcalls;
mod watch;
pub mod wcheap;
pub mod wcdemand;
#[cfg(feature = "diagnostics")]
mod writers;

pub use host::{
    alt_enter, ask_display_mode, closes_game_window, display_mode_status, mesh_shader_support, on_background_thread,
    on_every_report, on_failure, on_frame_thread, on_report, on_window_gone, on_window_input,
    require_gameplay_device, set_frame_threads, window_input,
};
pub use hostmem::title_wc_heap;
pub use titleviews::title_memory_view;
/// For the runtime's changes of mapping (`larp-hle` xmem): `f`, a call
/// that maps (`unmap` false) or takes away (true) a view of title memory,
/// timed with our own memory-map calls in diagnostics builds.
pub fn mapping_call<T>(unmap: bool, f: impl FnOnce() -> T) -> T {
    let _zone = if unmap {
        larp_tracy::zone!("title memory: unmap a view")
    } else {
        larp_tracy::zone!("title memory: map a view")
    };
    vmcalls::timed(f, |_| if unmap { vmcalls::Vm::Unmap } else { vmcalls::Vm::Map })
}
/// The runtime's memory-map calls other than mapping a view into a
/// placeholder and taking one away ([`mapping_call`]).
#[derive(Clone, Copy)]
pub enum MappingCall {
    /// Splitting a placeholder around a range before mapping a view there,
    /// or joining the placeholders a range lies over.
    Split,
}
/// For the runtime's other memory-map calls: `f`, a call of kind `kind`,
/// timed with our own memory-map calls in diagnostics builds; `ok` says
/// whether it did what it was asked (a split that failed is counted apart).
pub fn mapping_call_of<T>(kind: MappingCall, f: impl FnOnce() -> T, ok: impl FnOnce(&T) -> bool) -> T {
    let _zone = match kind {
        MappingCall::Split => larp_tracy::zone!("title memory: split a placeholder"),
    };
    vmcalls::timed(f, |r| match kind {
        MappingCall::Split if ok(r) => vmcalls::Vm::Split,
        MappingCall::Split => vmcalls::Vm::SplitFailed,
    })
}
/// Diagnostics, for the runtime's changes of mapping: counts `n` under
/// `what` (0 scattered mappings, 1 their pages, 2 their runs of addresses
/// that follow one another, 3 pages mapped where they are shown already,
/// 4 placeholder splits not made as the range was known to be one
/// placeholder, 5 of those mappings failing all the same).
pub fn mapping_note(what: usize, n: u64) {
    #[cfg(feature = "diagnostics")]
    vmcalls::mapping_note(what, n);
    #[cfg(not(feature = "diagnostics"))]
    let _ = (what, n);
}
/// Where a change of title memory's mapping comes from ([`mapping_change`]).
#[derive(Clone, Copy)]
pub enum MappingOrigin {
    /// `XMemMapPhysicalPages` called by `XMemMapPhysicalPagesScatter`, page
    /// by page.
    Scatter,
    /// `XMemMapPhysicalPages` called by the title, returning to `at`; the
    /// title's image is at `image` (0 unknown).
    Title { at: usize, image: usize },
}
/// Diagnostics: one change of title memory's mapping from `origin`, mapping
/// (`map`) or clearing `pages` pages.
pub fn mapping_change(origin: MappingOrigin, map: bool, pages: u64) {
    #[cfg(feature = "diagnostics")]
    vmcalls::mapping_change(origin, map, pages);
    #[cfg(not(feature = "diagnostics"))]
    let _ = (origin, map, pages);
}
pub use watch::{
    ViewShort, kernel_write_begins, kernel_wrote, title_memory_reading, title_memory_remapped,
    title_memory_remapping,
    title_memory_view_again, title_memory_view_call, title_memory_view_cut, title_memory_view_short,
};

fn enabled_by_default(name: &str) -> bool {
    !std::env::var(name).is_ok_and(|value| {
        let value = value.trim();
        value == "0" || value.eq_ignore_ascii_case("off")
    })
}

static TITLE_IMAGE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Records where the title's main image is mapped, for what reads the
/// title's globals (the speedometer, `LARP_SPEEDOMETER`).
pub fn title_image_mapped(base: usize) {
    TITLE_IMAGE.store(base, std::sync::atomic::Ordering::Release);
}

static BRAKE_HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Records whether the pad given to the title holds brake/reverse (its left
/// trigger), for the speedometer's R.
pub fn brake_held(held: bool) {
    BRAKE_HELD.store(held, std::sync::atomic::Ordering::Relaxed);
}

/// The player's gearbox as Manual 6 last read it, for the speedometer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GearboxShown {
    /// The engaged gear as a driver counts it: 0 reverse, 1 first, and so on.
    pub gear: u8,
    /// Manual mode is on (the driver picks the gear).
    pub manual: bool,
    /// The engine's speed now and its top speed, in revolutions a minute.
    pub rpm: u32,
    pub redline_rpm: u32,
    /// A downshift was refused (it would over-rev) a moment ago.
    pub refused: bool,
}

/// How long a [`gearbox_shown`] reading stays good: the gearbox is read every
/// physics step, so a reading this old is of a car no longer driven.
const GEARBOX_FRESH: std::time::Duration = std::time::Duration::from_millis(500);

static GEARBOX: std::sync::Mutex<Option<(GearboxShown, std::time::Instant)>> = std::sync::Mutex::new(None);

/// Records the player's gearbox, as read in the title's gearbox update.
pub fn gearbox_shown(shown: GearboxShown) {
    *GEARBOX.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some((shown, std::time::Instant::now()));
}

/// The player's gearbox, if [`gearbox_shown`] has read it just now (not in an
/// electric car, on a bicycle or train, or before the car is found).
pub(crate) fn gearbox() -> Option<GearboxShown> {
    let (shown, at) = (*GEARBOX.lock().unwrap_or_else(std::sync::PoisonError::into_inner))?;
    (at.elapsed() < GEARBOX_FRESH).then_some(shown)
}

/// Whether brake/reverse is held ([`brake_held`]).
pub(crate) fn brake() -> bool {
    BRAKE_HELD.load(std::sync::atomic::Ordering::Relaxed)
}

/// Where the title's main image is mapped, once it is.
pub(crate) fn title_image() -> Option<usize> {
    match TITLE_IMAGE.load(std::sync::atomic::Ordering::Acquire) {
        0 => None,
        base => Some(base),
    }
}
