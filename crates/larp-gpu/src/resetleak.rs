//! The card's memory around the title's frame reset, in every build.
//!
//! A frame reset (a setting of the menu's that the title's reset applies:
//! the upscaler and its mode, the shadow quality) has the title release its
//! render targets, its alias pool and its upscaler context and make them
//! again. The card then holds the new set, and of the old one whatever
//! something of the layer's still holds: a list not yet let go, a
//! descriptor slot the title has not written again
//! (`crate::descriptor::host` `HostHeap::kept`), a staged view, a
//! submission still running (`crate::host` `retire`). The periodic line
//! (`crate::cardmem` `summary`) comes every 900 frames, and two of them do
//! not say which of these it was: a run whose picture froze after a reset
//! had `Textures` 1.0 GB higher half a minute later and nothing between.
//!
//! So a line is said, with the pools as `crate::hostmem` counts them and
//! what tells the holders apart:
//! - as the reset begins ([`reset_begins`], from `crate::dlss::resetting`);
//! - as the title destroys and makes its upscaler context and, a frame
//!   later, after a DLSS feature was made or released ([`snapshot`],
//!   [`ask`]);
//! - [`AFTER`] frames after the reset began ([`tick`], from the frame's
//!   begin), each with a walk of the descriptor slots.
//!
//! What the lines of a reset are compared with is the mark: the account
//! as it stood at a frame's begin at most [`ROLL`] frames before the reset
//! ([`tick`]). Not as it stands where the reset is hooked: the title gives
//! its alias pool back before the first callback that makes anything
//! again, the hooked one (`larp_game` `settings.rs` `When::Reset`), so by
//! then some of the old set may be released already. (Before the first
//! [`ROLL`] frames there is no such mark, and the hook's own line is it.)
//!
//! What a line says:
//! - the pools on the card and the layer's heaps' free space, and each
//!   pool's change since the mark;
//! - by pool, the objects made and those the host destroyed since the
//!   mark, with their bytes, and the same since the start
//!   (`crate::hostmem::turnover`): what the reset freed, and whether
//!   before it made the new;
//! - the card's use and budget as the system counts them, and of the use
//!   what no pool names (NGX's and Streamline's own, the driver's, the swap
//!   chain, pipelines);
//! - the title's textures alive and their host copies, those in the alias
//!   pool and those made for placed views apart, against every host
//!   texture alive: the rest are host copies no title texture owns
//!   (`crate::resource::owned_now`);
//! - what waits for a submission to finish, the DLSS features made and
//!   released, what DLSS-G says it takes, the placements of the alias pool;
//! - with the walk: the textures descriptor slots hold, and of them those
//!   nothing but slots holds, which the title has released.
//!
//! Nothing here frees anything.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DIMENSION_BUFFER;

use crate::hostmem::{POOLS, Place};

const N: usize = POOLS.len();

/// Frames after a reset's begin at which the memory is said again: once
/// the lists of the frames in flight have run, once what lingers a few
/// frames is gone, and once what is still held is held for good.
const AFTER: [u64; 3] = [8, 120, 600];

/// Resets begun since the start.
static RESETS: AtomicU64 = AtomicU64::new(0);
/// The frame the last reset began in (`u64::MAX`: none, or all of
/// [`AFTER`] said), and how many of [`AFTER`] are said.
static RESET_FRAME: AtomicU64 = AtomicU64::new(u64::MAX);
static NEXT: AtomicU64 = AtomicU64::new(0);
/// A line is wanted at the next frame's begin ([`ask`]).
static ASKED: AtomicBool = AtomicBool::new(false);

/// Frames between two marks taken while no reset's lines are due.
const ROLL: u64 = 256;

/// The account at a moment.
#[derive(Clone, Copy)]
struct Mark {
    frame: u64,
    pools: [u64; N],
    made: [[u64; 2]; N],
    freed: [[u64; 2]; N],
    used: u64,
    textures: u64,
}

/// The mark the last reset's lines are compared with (module comment),
/// and the one taken last at a frame's begin.
static MARK: Mutex<Option<Mark>> = Mutex::new(None);
static ROLLING: Mutex<Option<Mark>> = Mutex::new(None);

/// The account now, without a line.
fn mark() -> Mark {
    let card = Place::Card as usize;
    let account = crate::hostmem::now();
    let (made, freed) = crate::hostmem::turnover();
    Mark {
        frame: crate::frame::current(),
        pools: std::array::from_fn(|i| account.pools[i][card]),
        made,
        freed,
        // (As the layer goes by it this frame: asked of the system once a
        // frame at most.)
        used: crate::cardmem::figures().map_or(0, |f| f.used),
        textures: crate::resource::HOST_TEXTURES[1].load(Relaxed),
    }
}

fn mb(bytes: u64) -> u64 {
    bytes >> 20
}

fn signed_mb(now: u64, was: u64) -> i64 {
    (now as i64 - was as i64) / (1 << 20)
}

/// The title's frame reset begins (`crate::dlss::resetting`, on the title's
/// render thread, in the first callback of the reset that makes anything
/// again): the memory as it is, against the mark taken before the reset,
/// which the lines after it are compared with too.
pub(crate) fn reset_begins() {
    let n = RESETS.fetch_add(1, Relaxed) + 1;
    crate::hostmem::say_anew();
    let before = *ROLLING.lock().unwrap_or_else(|e| e.into_inner());
    let now = say(&format!("the title's frame reset {n} begins"), true, before);
    *MARK.lock().unwrap_or_else(|e| e.into_inner()) = Some(before.unwrap_or(now));
    NEXT.store(0, Relaxed);
    RESET_FRAME.store(crate::frame::current(), Relaxed);
}

/// A line now, `what` happened; without the walk of the descriptor slots.
/// For callers that hold no lock of the layer's.
pub(crate) fn snapshot(what: &str) {
    let since = *MARK.lock().unwrap_or_else(|e| e.into_inner());
    say(what, false, since);
}

/// A line at the next frame's begin: for callers that hold locks (a DLSS
/// feature's making and release).
pub(crate) fn ask() {
    ASKED.store(true, Relaxed);
}

/// The title's frame `frame` begins (`crate::frame`): the lines asked for
/// and those due after a reset ([`AFTER`]).
pub(crate) fn tick(frame: u64) {
    let begun = RESET_FRAME.load(Relaxed);
    if begun == u64::MAX && frame.is_multiple_of(ROLL) {
        *ROLLING.lock().unwrap_or_else(|e| e.into_inner()) = Some(mark());
    }
    if begun == u64::MAX && !ASKED.load(Relaxed) {
        return;
    }
    let since = *MARK.lock().unwrap_or_else(|e| e.into_inner());
    if ASKED.swap(false, Relaxed) {
        say("the frame after a DLSS feature was made or released", false, since);
    }
    if begun == u64::MAX {
        return;
    }
    let next = NEXT.load(Relaxed) as usize;
    let Some(&after) = AFTER.get(next) else {
        RESET_FRAME.store(u64::MAX, Relaxed);
        return;
    };
    if frame >= begun.saturating_add(after) {
        NEXT.store(next as u64 + 1, Relaxed);
        if next + 1 == AFTER.len() {
            RESET_FRAME.store(u64::MAX, Relaxed);
        }
        say(&format!("{after} frames after the title's frame reset began"), true, since);
    }
}

/// The line: the memory now, `what` happened, against `since` (the last
/// reset's mark) where there is one; `walk`: with the descriptor slots'
/// textures. What it read, as a mark.
fn say(what: &str, walk: bool, since: Option<Mark>) -> Mark {
    let card = Place::Card as usize;
    let account = crate::hostmem::now();
    let pools: [u64; N] = std::array::from_fn(|i| account.pools[i][card]);
    let (made, freed) = crate::hostmem::turnover();
    let layer = account.total(Place::Card);
    let system = crate::host::host().and_then(|h| h.video_memory_groups()).map(|[own, _]| own);
    let used = system.map_or(0, |own| own[1]);
    let [alive, with_copy, copy_bytes, in_pool, in_pool_bytes, placed, placed_bytes] = crate::resource::owned_now();
    let host_textures = [0, 1].map(|i| crate::resource::HOST_TEXTURES[i].load(Relaxed));
    let mark = Mark { frame: crate::frame::current(), pools, made, freed, used, textures: host_textures[1] };
    // Since the start, for the pools with any: a mark taken late (see the
    // module comment) leaves these to subtract by hand.
    let totals = POOLS
        .iter()
        .enumerate()
        .filter(|&(i, _)| made[i][0] != 0)
        .map(|(i, pool)| {
            format!("{pool:?} made {} ({} MB) freed {} ({} MB)", made[i][0], mb(made[i][1]), freed[i][0], mb(freed[i][1]))
        })
        .collect::<Vec<_>>()
        .join("; ");

    let now = account
        .largest(Place::Card)
        .iter()
        .map(|(pool, bytes)| format!("{pool:?} {}", mb(*bytes)))
        .collect::<Vec<_>>()
        .join(", ");
    let (changed, turnover) = match since {
        Some(m) => {
            let changed = POOLS
                .iter()
                .enumerate()
                .filter(|&(i, _)| pools[i].abs_diff(m.pools[i]) >= 1 << 20)
                .map(|(i, pool)| format!("{pool:?} {:+}", signed_mb(pools[i], m.pools[i])))
                .collect::<Vec<_>>()
                .join(", ");
            let turnover = POOLS
                .iter()
                .enumerate()
                .filter(|&(i, _)| made[i][0] != m.made[i][0] || freed[i][0] != m.freed[i][0])
                .map(|(i, pool)| {
                    format!(
                        "{pool:?} made {} ({} MB) freed {} ({} MB)",
                        made[i][0] - m.made[i][0],
                        mb(made[i][1] - m.made[i][1]),
                        freed[i][0] - m.freed[i][0],
                        mb(freed[i][1] - m.freed[i][1]),
                    )
                })
                .collect::<Vec<_>>()
                .join("; ");
            (changed, turnover)
        }
        None => (String::new(), String::new()),
    };
    let [waiting, swept_waiting, at_once, kept] = crate::host::retired_now();
    let [features_made, features_released] = crate::dlss::features();
    let [pipelines_made, pipelines_loaded, ..] = crate::pipeline::host_counts();
    tracing::info!(
        pools_mb = %now,
        free_in_layer_heaps_mb = mb(account.free[card]),
        layer_mb = mb(layer),
        card_mb = mb(used),
        budget_mb = system.map_or(0, |own| mb(own[0])),
        // Of the card's use, what no pool names.
        unaccounted_mb = signed_mb(used, layer),
        // The mark: the frame it was taken at (0: none yet).
        mark_frame = since.map_or(0, |m| m.frame),
        since_mark_mb = %changed,
        card_since_mark_mb = since.map_or(0, |m| signed_mb(used, m.used)),
        made_and_freed_since_mark = %turnover,
        made_and_freed_since_start = %totals,
        frame = crate::frame::current(),
        "card memory at a frame reset: {what}"
    );
    // (Two lines: a line holds 32 fields at most.)
    tracing::info!(
        title_textures = alive,
        with_host_copy = with_copy,
        host_copies_mb = mb(copy_bytes),
        in_alias_pool = in_pool,
        in_alias_pool_mb = mb(in_pool_bytes),
        placed_views = placed,
        placed_views_mb = mb(placed_bytes),
        host_textures = host_textures[0],
        host_textures_mb = mb(host_textures[1]),
        // Host textures alive that no title texture owns: retired and
        // still held, and the layer's own.
        unowned_mb = signed_mb(host_textures[1], copy_bytes),
        host_textures_since_mark_mb = since.map_or(0, |m| signed_mb(host_textures[1], m.textures)),
        retired_waiting = waiting,
        swept_waiting,
        retired_at_once = at_once,
        retired_kept = kept,
        submissions = format_args!("{} started, {} finished", crate::host::started(), crate::host::finished()),
        dlss_features = format_args!("{features_made} made, {features_released} released"),
        // DLSS-G's own estimate, as of its last state asked (0: none).
        dlssg_estimated_mb = mb(crate::streamline::dlssg_estimated_vram()),
        pool_placements = crate::regions::pool_placements(),
        pipelines = pipelines_made + pipelines_loaded,
        frame = crate::frame::current(),
        "card memory at a frame reset: {what}: host textures and what holds them"
    );
    if walk {
        slots(what);
    }
    mark
}

/// The textures the descriptor slots hold now
/// (`crate::descriptor::kept_resources`), and of them those nothing else
/// holds: the title released them and has not written the slots again, so
/// the card keeps them for as long as it does not. `what`: the line this
/// follows.
fn slots(what: &str) {
    let Some(host) = crate::host::host() else { return };
    let began = std::time::Instant::now();
    let kept = crate::descriptor::kept_resources();
    let (mut textures, mut buffers) = (0u64, 0u64);
    let mut only: Vec<(u64, u64, u32, i32, u32)> = Vec::new();
    for (resource, slots) in kept.values() {
        // SAFETY: a plain query of a live resource (a share is held).
        let desc = unsafe { resource.GetDesc() };
        if desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
            buffers += 1;
            continue;
        }
        textures += 1;
        // Each slot holds a share, and the walk holds one: with no more,
        // no title texture, list or registry holds it.
        if crate::host::references(resource) <= slots.saturating_add(1) {
            // SAFETY: a plain query on a live device.
            let bytes = unsafe { host.device.GetResourceAllocationInfo(0, &[desc]).SizeInBytes };
            only.push((bytes, desc.Width, desc.Height, desc.Format.0, *slots));
        }
    }
    only.sort_unstable_by_key(|o| std::cmp::Reverse(o.0));
    let only_bytes: u64 = only.iter().map(|o| o.0).sum();
    let largest = only
        .iter()
        .take(8)
        .map(|&(bytes, width, height, format, slots)| format!("{width}x{height} f{format} {} MB in {slots} slots", mb(bytes)))
        .collect::<Vec<_>>()
        .join("; ");
    tracing::info!(
        textures_in_slots = textures,
        buffers_in_slots = buffers,
        held_by_slots_alone = only.len(),
        held_by_slots_alone_mb = mb(only_bytes),
        largest = %largest,
        walk_ms = began.elapsed().as_millis() as u64,
        "card memory at a frame reset: {what}: textures the descriptor slots hold, and those of them nothing else \
         holds (released by the title, their slots not written since)"
    );
    if only_bytes >= 128 << 20 {
        tracing::warn!(
            held_by_slots_alone = only.len(),
            held_by_slots_alone_mb = mb(only_bytes),
            "card memory at a frame reset: {what}: textures the title released stay on the card because descriptor \
             slots it has not written again still show them"
        );
    }
}
