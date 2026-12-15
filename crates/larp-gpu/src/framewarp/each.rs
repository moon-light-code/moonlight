//! Frame Warp of every picture shown, with DLSS frame generation
//! (`LARP_FRAME_WARP_WITH_FG=each`): the pictures DLSS-G makes are warped
//! too, each to its own moment, and the interface is laid on last.
//!
//! NVIDIA documents Frame Warp and frame generation as not going together,
//! so this is an experiment, off unless asked for. What it does follows
//! `chasmlol/reflex2-framewarp-reshade` (MIT), which does the same from
//! outside a game; here the layer owns both ends.
//!
//! With DLSS-G on, one present of the layer's to Streamline's proxy becomes
//! several presents of the system swap chain under it, made by a thread of
//! Streamline's on a queue of Streamline's: first the pictures it generated
//! on the way from the frame before, last the title's own picture.
//! `crate::presenthook` brings each of them here ([`presenting`]) before it
//! is made. Read on one machine (RTX 5080, DLSS-G through Streamline
//! 2.14.16, the title at 30 frames a second), at 2x and at 3x: two and
//! three presents to each of the layer's, about half a millisecond apart,
//! after the layer's present has returned and before its next begins, 60
//! and 90 a second; the last of them is the title's picture to the bit (in
//! every one of twelve frames read back at each), and the ones before it
//! lie between the frame before's and it, in the order of their time (at 2x
//! as far from the one as from the other; at 3x the first nearer the frame
//! before's, the second nearer the frame's own):
//! `LARP_FRAME_WARP_EACH_ORDER`. 4x and above were not run. The swap chain
//! was made by Streamline on another queue than the layer's graphics queue.
//!
//! The layer's side, for a frame DLSS-G generates to
//! (`crate::dlssfg::streamline_frame`): the picture it presents is left
//! without the interface (the title's planes over it, the layer's panel),
//! which is drawn into a texture of ours instead ([`record_layer`]), and
//! the frame's camera, consumed input and depth are handed over with it
//! ([`give`]). A frame DLSS-G does not generate to (a menu, a loading
//! screen, one read back) is presented as it always was, interface and
//! all, and is left alone here.
//!
//! The interface can be kept off the warp only where the title presents it
//! as a plane of its own. At 1920x1080 and 2560x1440 it does. At 3840x2160
//! the title presents one picture with the interface in it: there every
//! picture is still warped and the interface moves with it (29 points at a
//! turn of half a degree), and only the layer's panel is laid on last. The
//! layer's warp without frame generation warps that same picture (read in
//! `Host::present`, not run here).
//!
//! Every picture is turned about what its camera circles ([`about`]), and a
//! turn changes a step a picture ([`attack`]), with NVIDIA's runtime as with the stand-in:
//! see [`turn_for`] for what was seen without each.
//!
//! At each picture: which frame's it is and its place among that frame's
//! pictures ([`Bursts`]); the camera it was drawn with (the frame's own
//! for the title's picture, one partway from the frame before's for a
//! generated one, `super::track::partway`) and the camera to show it with
//! (`super::track::Tracker::aim`: the input since, read as much before now as the
//! picture is shown before the title's own); the warp between the two, by
//! NVIDIA's runtime or the layer's own stand-in (`super::stand_in`); then
//! the interface over it. All on the swap chain's own queue, before the
//! picture's present. A picture whose place is not known for sure (the
//! count of pictures to a frame has not held) is not warped; the interface
//! is laid over it all the same.
//!
//! That queue is never told to wait for the layer's. DLSS-G holds the
//! queue the layer presents on until its own work for a frame is done
//! (`DLSSGQueueParallelismMode::eBlockPresentingClientQueue`, the only mode
//! on D3D12), so a wait the other way round closes a ring as soon as a
//! picture is taken for a frame whose list the layer's queue has not come
//! to: both queues stood still for good once, at 3x, when the pictures
//! were held up here for some milliseconds each, and did not again with
//! the wait gone (the ring itself was not seen, only read from Streamline's
//! header and the stall).
//!
//! What stands in for the wait is asking, never waiting, whether the card
//! has run the layer's list for a frame ([`written`]), and that also says
//! which frame a picture is of ([`frame_for`]): frame generation shows a
//! frame's pictures once the card has made them, so a picture is of the
//! newest frame written. With the card idle that is the layer's latest
//! present. With the card the slower side (3840x2160, DLAA, 3x, the card at
//! 99%) the layer has presented again before the later pictures of a frame
//! come, and counting by the layer's presents alone puts the title's own
//! picture second of three. A picture of a frame the card has not written
//! (none seen in steady play) takes the newest written frame's interface
//! and is not warped.
//!
//! Switches, each read once: `LARP_FRAME_WARP_WITH_FG=each` asks for this
//! (with Frame Warp on, `frame_warp = on`); `LARP_FRAME_WARP_BACKEND=
//! reproject` warps with the layer's own stand-in instead of NVIDIA's
//! runtime, to see and measure this path without it (a turn of the picture:
//! not Reflex 2, and never said to be); `LARP_FRAME_WARP_EACH_ORDER=
//! <frames>` reads the pictures of that many frames back, two frames in a
//! row at a time and from one whose camera turned, and says how far each is
//! from the title's own picture of its frame and of the frame before;
//! `LARP_FRAME_WARP_EACH_DUMP=<folder>` also writes those pictures there as
//! they went on to the screen, raw.

use std::any::Any;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::IDXGISwapChain3;
use windows::core::Interface;

use super::track::{self, Observed, Share, Tracker};
use super::{Backend, ConsumedInput, WarpState};
use crate::dlssfg::{Over, View};
use crate::host::Host;
use crate::presenthook::Picture;

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

// ============================================================================
// Which frame a picture is of, and its place among that frame's pictures
// ============================================================================

/// The layer's latest present when a picture comes, by that present's
/// number: the newest frame the picture can be of ([`frame_for`] says which
/// it is of). A picture that comes from another thread while the layer is
/// inside a present is not yet of that present's frame.
pub(crate) fn frame_of(p: &Picture) -> u64 {
    if p.inside && !p.own_thread {
        p.proxy.saturating_sub(1)
    } else {
        p.proxy
    }
}

/// Frames in a row that must each have been shown as the pictures expected
/// before a picture's place is taken as known.
const STEADY: u32 = 3;

/// A picture's place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Placed {
    /// Among its frame's pictures, 0 the first shown.
    pub(crate) place: u32,
    /// How many pictures its frame is to be shown as (0: not known).
    pub(crate) pictures: u32,
    /// Whether the place can be acted on: the frames before were each shown
    /// as expected, and this picture is within its frame's count.
    pub(crate) sure: bool,
    /// Between two of a frame's pictures on the screen, nanoseconds.
    pub(crate) apart_ns: u64,
    /// Between the presents of two of a frame's pictures, nanoseconds.
    pub(crate) gap_ns: u64,
}

/// The pictures as they come, counted by the frame they are of.
#[derive(Default, Debug)]
pub(crate) struct Bursts {
    /// The frame whose pictures are coming, how many came, how many were expected.
    frame: u64,
    shown: u32,
    expected: u32,
    began_ns: u64,
    last_ns: u64,
    /// Between the first pictures of two frames, smoothed (0: not known).
    interval_ns: u64,
    /// Between two pictures of one frame, smoothed.
    gap_ns: u64,
    /// Frames in a row shown as expected, each following the one before.
    steady: u32,
}

impl Bursts {
    /// A picture of the frame `frame`, which is to be shown as `expected`
    /// pictures (0: nothing was handed over with it), at `now`.
    pub(crate) fn picture(&mut self, frame: u64, expected: u32, now: u64) -> Placed {
        if self.last_ns == 0 || frame != self.frame {
            let follows = self.last_ns != 0 && frame == self.frame + 1;
            let whole = follows && self.expected != 0 && self.shown == self.expected;
            self.steady = if whole {
                self.steady.saturating_add(1)
            } else {
                0
            };
            let since = now.saturating_sub(self.began_ns);
            if follows && (1_000_000..=250_000_000).contains(&since) {
                self.interval_ns = if self.interval_ns == 0 {
                    since
                } else {
                    (self.interval_ns * 3 + since) / 4
                };
            } else {
                self.interval_ns = 0;
            }
            self.frame = frame;
            self.shown = 0;
            self.began_ns = now;
        } else {
            let gap = now.saturating_sub(self.last_ns);
            self.gap_ns = if self.gap_ns == 0 {
                gap
            } else {
                (self.gap_ns * 3 + gap) / 4
            };
        }
        self.expected = expected;
        self.last_ns = now;
        let place = self.shown;
        self.shown += 1;
        Placed {
            place,
            pictures: expected,
            sure: self.steady >= STEADY
                && expected != 0
                && place < expected
                && self.interval_ns != 0,
            apart_ns: if expected == 0 {
                0
            } else {
                self.interval_ns / u64::from(expected)
            },
            gap_ns: self.gap_ns,
        }
    }

    fn forget(&mut self) {
        *self = Bursts::default();
    }
}

/// What is known of a frame handed over when a picture comes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Known {
    pub(crate) number: u64,
    /// How many pictures it is to be shown as, and how many have come.
    pub(crate) pictures: u32,
    pub(crate) shown: u32,
    /// Whether the card has run the layer's list that wrote its things.
    pub(crate) written: bool,
}

/// Which frame a picture is of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Of {
    /// The frame at this index of those known.
    Its(usize),
    /// A frame handed over that the card has not written yet; the newest
    /// written one, if any, is at the index.
    Unwritten(Option<usize>),
    /// A frame that was not handed over: presented as it always was.
    Other,
}

/// Which of the frames `known` (oldest first) a picture is of that comes
/// while `latest` is the layer's latest present.
///
/// Frame generation shows a frame's pictures once the card has made them,
/// which is after it ran the layer's list for the frame: a picture is of
/// the newest frame the card has written. With the card idle that is the
/// layer's latest present; with the card the slower side the layer has
/// presented again by the time the later pictures of a frame come (read at
/// 3840x2160, DLAA, 3x, the card at 99%: between two presents of the
/// layer's came the second generated picture and the own picture of the
/// frame before, then the first generated picture of the frame). A frame
/// before the latest whose pictures have all come gets no more of them.
pub(crate) fn frame_for(known: &[Known], latest: u64) -> Of {
    let newest = known.iter().rposition(|f| f.number <= latest && f.written);
    if let Some(i) = newest {
        let f = &known[i];
        if f.number == latest || (f.number + 1 == latest && f.shown < f.pictures) {
            return Of::Its(i);
        }
    }
    if known.iter().any(|f| f.number == latest) {
        Of::Unwritten(newest)
    } else {
        Of::Other
    }
}

// ============================================================================
// What the layer hands over with a frame
// ============================================================================

/// The interface of one frame: the title's planes over its picture and the
/// layer's panel, drawn over nothing. Premultiplied by its alpha, as the
/// planes are, so it goes over a picture with one and one minus its alpha.
pub(crate) struct Layer {
    pub(crate) texture: ID3D12Resource,
    size: [u32; 2],
    format: DXGI_FORMAT,
}

// SAFETY: a D3D12 resource is free-threaded; the rest is plain.
unsafe impl Send for Layer {}
// SAFETY: as above.
unsafe impl Sync for Layer {}

/// Between uses a layer is readable by pixel shaders.
const LAYER_REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;

/// The most layers there are: one is drawn again only when nothing names
/// it any more, and a frame's is named until its last picture's list ran.
const LAYERS: usize = 8;

static POOL: Mutex<Vec<Arc<Layer>>> = Mutex::new(Vec::new());

/// What the layer hands over with a present DLSS-G generates to.
pub(crate) struct Given {
    /// The pictures the frame is to be shown as: the generated ones and its own.
    pub(crate) pictures: u32,
    pub(crate) view: View,
    pub(crate) consumed: ConsumedInput,
    /// The title said the frame does not follow the one before.
    pub(crate) reset: bool,
    pub(crate) depth: ID3D12Resource,
    pub(crate) depth_size: [u32; 2],
    pub(crate) depth_inverted: bool,
    /// Whatever keeps `depth` as it is while this lives.
    pub(crate) keep: Arc<dyn Any + Send + Sync>,
    pub(crate) layer: Arc<Layer>,
    /// Whether anything was drawn into the layer.
    pub(crate) laid: bool,
    /// The layer's queue has written the depth and the layer once this
    /// fence passes this value.
    pub(crate) written: (ID3D12Fence, u64),
    /// The size and format of the picture presented.
    pub(crate) size: [u32; 2],
    pub(crate) format: DXGI_FORMAT,
    /// The picture presented, as the layer keeps it for DLSS-G, where a copy
    /// may read it: only read to tell which of a frame's pictures is the
    /// title's own (`LARP_FRAME_WARP_EACH_ORDER`).
    pub(crate) picture: Option<ID3D12Resource>,
}

struct Frame {
    /// The number of the layer's present it went with.
    number: u64,
    given: Given,
    /// What the tracker made of it, once its first picture came.
    seen: Option<Option<Observed>>,
    /// How far its camera turned from the frame before's, degrees.
    moved_deg: f64,
    /// How many of its pictures have come.
    shown: u32,
}

/// Frames kept: the layer's latest and the ones before it whose pictures
/// may still be coming.
const FRAMES: usize = 4;

/// A list of ours and its allocator, and our fence's value behind its last run.
struct OwnList {
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    sent: u64,
}

/// The most lists: a picture waits for the oldest to finish past that.
const LISTS: usize = 16;

/// What the pictures are worked on with: the swap chain's queue and lists
/// and a fence of ours for it.
struct Gpu {
    /// The system swap chain this was made for.
    chain: usize,
    queue: ID3D12CommandQueue,
    /// Whether that queue is another than the layer's graphics queue.
    foreign: bool,
    fence: ID3D12Fence,
    sent: u64,
    lists: Vec<OwnList>,
    /// The picture's copy a warp reads, in the copy-destination state
    /// between uses, with its size and format.
    work: Option<(ID3D12Resource, [u32; 2], DXGI_FORMAT)>,
    /// Things lists of ours name, each until our fence passes its value.
    retiring: Vec<(u64, Box<dyn Any + Send>)>,
}

impl Gpu {
    fn new(host: &Host, chain: &IDXGISwapChain3) -> Option<Gpu> {
        let Some((queue, how)) = crate::presenthook::swap_queue(chain) else {
            tracing::warn!(
                "frame warp, each picture: the queue the system swap chain presents on is not known; nothing can be done \
                 to a picture on its way, so the frames are presented as they always were"
            );
            return None;
        };
        let foreign = queue.as_raw() != host.graphics_queue().as_raw();
        // SAFETY: plain object creation.
        let fence = match unsafe {
            host.device
                .CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE)
        } {
            Ok(fence) => fence,
            Err(error) => {
                tracing::warn!(%error, "frame warp, each picture: no fence; the frames are presented as they always were");
                return None;
            }
        };
        tracing::info!(
            queue = format_args!("{:p}", queue.as_raw()),
            another_than_the_layers = foreign,
            known_by = how,
            "frame warp, each picture: the pictures are worked on on the queue the system swap chain presents on"
        );
        Some(Gpu {
            chain: chain.as_raw() as usize,
            queue,
            foreign,
            fence,
            sent: 0,
            lists: Vec::new(),
            work: None,
            retiring: Vec::new(),
        })
    }

    fn reap(&mut self) -> u64 {
        // SAFETY: our fence.
        let finished = unsafe { self.fence.GetCompletedValue() };
        self.retiring.retain(|(value, _)| *value > finished);
        finished
    }

    /// Waits, no longer than `most`, for our fence to pass `value`.
    fn wait(&self, value: u64, most: Duration) {
        let until = Instant::now() + most;
        // SAFETY: our fence.
        while unsafe { self.fence.GetCompletedValue() } < value && Instant::now() < until {
            std::thread::sleep(Duration::from_micros(100));
        }
    }

    /// The picture's copy for a warp, of `size` and `format`.
    fn work(&mut self, host: &Host, size: [u32; 2], format: DXGI_FORMAT) -> Option<ID3D12Resource> {
        if let Some((texture, s, f)) = &self.work
            && *s == size
            && *f == format
        {
            return Some(texture.clone());
        }
        let texture = texture(
            host,
            size,
            format,
            D3D12_RESOURCE_FLAG_NONE,
            D3D12_RESOURCE_STATE_COPY_DEST,
        )?;
        // The one before may still be read by a list on its way.
        if let Some((old, _, _)) = self.work.replace((texture.clone(), size, format)) {
            self.retiring.push((self.sent, Box::new(old)));
        }
        Some(texture)
    }

    /// Records with `record` into a list of ours whose last run has
    /// finished, runs it on the swap chain's queue and signals our fence
    /// behind it. The queue is told to wait for nothing: what the list
    /// reads is written already ([`written`]). False if nothing ran.
    fn run(&mut self, host: &Host, record: impl FnOnce(&ID3D12GraphicsCommandList)) -> bool {
        let mut finished = self.reap();
        let mut index = self.lists.iter().position(|l| l.sent <= finished);
        if index.is_none() && self.lists.len() >= LISTS {
            // A picture is on its way to the screen: not for long.
            let oldest = self.lists.iter().map(|l| l.sent).min().unwrap_or(0);
            self.wait(oldest, Duration::from_millis(100));
            finished = self.reap();
            index = self.lists.iter().position(|l| l.sent <= finished);
            if index.is_none() {
                return false;
            }
        }
        let index = match index {
            Some(i) => i,
            None => {
                // SAFETY: plain object creation.
                let made = unsafe {
                    (|| -> windows::core::Result<OwnList> {
                        let allocator: ID3D12CommandAllocator = host
                            .device
                            .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
                        let list: ID3D12GraphicsCommandList = host.device.CreateCommandList(
                            0,
                            D3D12_COMMAND_LIST_TYPE_DIRECT,
                            &allocator,
                            None,
                        )?;
                        list.Close()?;
                        Ok(OwnList {
                            allocator,
                            list,
                            sent: 0,
                        })
                    })()
                };
                match made {
                    Ok(list) => {
                        self.lists.push(list);
                        self.lists.len() - 1
                    }
                    Err(error) => {
                        tracing::warn!(%error, "frame warp, each picture: no list");
                        return false;
                    }
                }
            }
        };
        let own = &mut self.lists[index];
        // SAFETY: the list's last run has finished and `record` records into an open list.
        let recorded = unsafe {
            (|| -> windows::core::Result<()> {
                own.allocator.Reset()?;
                own.list.Reset(&own.allocator, None)?;
                record(&own.list);
                own.list.Close()
            })()
        };
        if let Err(error) = recorded {
            tracing::warn!(%error, "frame warp, each picture: a list did not record");
            return false;
        }
        let value = self.sent + 1;
        let ran = if self.foreign {
            // SAFETY: a closed list of ours, the swap chain's queue and our fence.
            unsafe {
                (|| -> windows::core::Result<()> {
                    self.queue.ExecuteCommandLists(&[Some(own.list.cast()?)]);
                    self.queue.Signal(&self.fence, value)
                })()
            }
        } else {
            host.run_own(&own.list, &self.fence, value)
        };
        if let Err(error) = ran {
            // The queue may hold the list all the same: nothing of it is let go.
            crate::host::fail(format_args!(
                "frame warp, each picture: a list sent could not be followed ({error})"
            ));
        }
        self.sent = value;
        own.sent = value;
        true
    }
}

/// Whether the layer's queue has written what `given` hands over: its
/// fence has passed the value behind the list that writes it. Asked, never
/// waited for.
fn written(given: &Given) -> bool {
    // SAFETY: a fence of the layer's; a plain query.
    unsafe { given.written.0.GetCompletedValue() >= given.written.1 }
}

fn texture(
    host: &Host,
    size: [u32; 2],
    format: DXGI_FORMAT,
    flags: D3D12_RESOURCE_FLAGS,
    state: D3D12_RESOURCE_STATES,
) -> Option<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size[0]),
        Height: size[1],
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: flags,
        ..Default::default()
    };
    let clear = D3D12_CLEAR_VALUE {
        Format: format,
        Anonymous: D3D12_CLEAR_VALUE_0 { Color: [0.0; 4] },
    };
    let cleared = (flags.0 & D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET.0 != 0)
        .then_some(&clear as *const D3D12_CLEAR_VALUE);
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain texture creation; the clear value lives through the call.
    let result = unsafe {
        host.device.CreateCommittedResource(
            &heap,
            D3D12_HEAP_FLAG_NONE,
            &desc,
            state,
            cleared,
            &mut made,
        )
    };
    match result {
        Ok(()) => made,
        Err(error) => {
            tracing::warn!(%error, width = size[0], height = size[1], format = format.0, "frame warp, each picture: no texture");
            None
        }
    }
}

// ============================================================================
// The state
// ============================================================================

#[derive(Default)]
struct Counts {
    pictures: u64,
    /// Of frames handed over, and of others (left alone).
    given: u64,
    other: u64,
    /// Whose place was not known for sure.
    unsure: u64,
    warped_nvidia: u64,
    warped_own: u64,
    /// Handed over and sure, but nothing to turn by.
    still: u64,
    /// A turn there was, and nothing warped it.
    unwarped: u64,
    laid: u64,
    other_size: u64,
    not_run: u64,
    /// Of the frame before the layer's latest present (the card behind
    /// the layer); of a frame the card had not written yet (the newest
    /// written frame's interface over it, no warp), and of those the ones
    /// no written frame was there for.
    behind: u64,
    not_written: u64,
    bare: u64,
    frames: u64,
    hook_us: u64,
    hook_us_most: u64,
    /// Pictures there was a turn for, the title's own and the generated
    /// ones, and the turns' sum in hundredths of a degree.
    turned_own: u64,
    turned_generated: u64,
    own_deg_x100: u64,
    generated_deg_x100: u64,
    /// Pictures turned about what the camera circles (a radius known), the
    /// radius of the last of them in millimetres, those of them of a
    /// camera in a vehicle, and those NVIDIA's warp was given a grown
    /// depth for (`super::nearer`).
    about_orbit: u64,
    radius_mm: u64,
    in_vehicle: u64,
    depth_grown: u64,
    /// Pictures turned of a camera in a vehicle and of one in the first
    /// person, whatever they were turned about; those turned about what
    /// the arm told from the camera's frames says ([`arm`]), the arm of the
    /// last of them in millimetres, and those it said nothing for yet.
    vehicle: u64,
    first: u64,
    by_arm: u64,
    arm_mm: u64,
    arm_unknown: u64,
}

/// A picture read back to tell which of a frame's pictures is the title's
/// own (`LARP_FRAME_WARP_EACH_ORDER`).
struct Compared {
    /// Our fence, and its value behind the list that read the picture back.
    fence: ID3D12Fence,
    value: u64,
    frame: u64,
    place: u32,
    pictures: u32,
    moved_deg: f64,
    turn_deg: f64,
    warped: bool,
    /// The picture as it came, the title's own picture of its frame, and
    /// the picture as it went on (`LARP_FRAME_WARP_EACH_DUMP`).
    came: ReadBack,
    title: ReadBack,
    went: Option<ReadBack>,
}

// SAFETY: D3D12 objects, free-threaded, handed to the one thread that reads them.
unsafe impl Send for Compared {}

type ReadBack = (ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT);

/// Which pictures are read back for that.
struct Order {
    armed: bool,
    /// Frames still to compare.
    left: u32,
    /// The later frame of the two being compared.
    until: u64,
}

/// Between two pairs of frames compared.
const ORDER_APART: u64 = 20;
/// A frame's camera must have turned this far for a pair to begin with it:
/// a generated picture and the title's own are told apart by what moved.
const ORDER_MOVED_DEG: f64 = 0.15;

impl Order {
    /// Whether this picture, of frame `number`, is read back.
    fn wants(&mut self, number: u64, placed: &Placed, moved_deg: f64) -> bool {
        if !self.armed {
            self.armed = true;
            self.left = std::env::var("LARP_FRAME_WARP_EACH_ORDER")
                .ok()
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(0);
        }
        if self.left == 0 || !placed.sure {
            return false;
        }
        let of_the_pair = self.until != 0 && (number == self.until || number + 1 == self.until);
        if !of_the_pair {
            if placed.place != 0 || moved_deg < ORDER_MOVED_DEG || number < self.until + ORDER_APART
            {
                return false;
            }
            self.until = number + 1;
        }
        if placed.place + 1 == placed.pictures {
            self.left -= 1;
        }
        true
    }
}

/// How fast a picture's turn may change of itself, radians a second, if
/// it is held at all ([`super::track::held_turn`]): `LARP_FRAME_WARP_EACH_ATTACK`,
/// degrees a second, 0 for a turn that is there at once as it is without
/// frame generation. Unset, 6.
///
/// Not held, a camera set turning by a stick is shown jumping by the whole
/// turn the tracker allows in a picture or two and then standing until the
/// title answers (measured at 30 frames a second with DLSS-G at 2x: 0.57
/// degrees, three frames), and a mouse turned round at once throws the
/// turn from one side to the other in a picture, whoever stands in front
/// of the camera with it (seen in play at 60 frames a second, not
/// measured). At 6 degrees a second the stick's start ran evenly into the
/// title's own turn in that trace; 9 left a picture or two standing.
fn attack() -> Option<f64> {
    static ATTACK: std::sync::OnceLock<Option<f64>> = std::sync::OnceLock::new();
    *ATTACK.get_or_init(|| {
        let degrees = match std::env::var("LARP_FRAME_WARP_EACH_ATTACK") {
            Ok(v) => match v.trim().parse::<f64>() {
                Ok(d) if d.is_finite() && d >= 0.0 => d,
                _ => {
                    tracing::warn!(
                        value = v,
                        "LARP_FRAME_WARP_EACH_ATTACK: expected degrees a second, 0 or more; 6"
                    );
                    ATTACK_DEGREES_A_SECOND
                }
            },
            Err(_) => ATTACK_DEGREES_A_SECOND,
        };
        (degrees > 0.0).then(|| degrees.to_radians())
    })
}

const ATTACK_DEGREES_A_SECOND: f64 = 6.0;

/// What a picture is turned about ([`turn_for`]).
#[derive(Clone, Copy, PartialEq, Debug)]
enum About {
    /// Its camera.
    Camera,
    /// What the camera circles, the title's own pictures alone (for comparing).
    OrbitOwn,
    /// What the camera circles, every picture.
    Orbit,
}

/// `LARP_FRAME_WARP_EACH_ORBIT`: unset or `1`, every picture is turned
/// about what the camera circles; `0`, about its camera; `own`, the title's
/// own pictures about what the camera circles and the made ones about
/// their camera.
fn about() -> About {
    static ABOUT: std::sync::OnceLock<About> = std::sync::OnceLock::new();
    *ABOUT.get_or_init(|| {
        match std::env::var("LARP_FRAME_WARP_EACH_ORBIT")
            .as_deref()
            .map(str::trim)
        {
            Ok("0") => About::Camera,
            Ok("own") => About::OrbitOwn,
            Ok("1") | Err(_) => About::Orbit,
            Ok(other) => {
                tracing::warn!(
                    value = other,
                    "LARP_FRAME_WARP_EACH_ORBIT: expected 0, 1 or own; 1"
                );
                About::Orbit
            }
        }
    })
}

/// The most a picture's camera is moved to keep what it circles in place,
/// metres: the turn the tracker allows on foot at 60 frames a second (1.29
/// degrees) about a pivot 6 m off is 13.5 cm. The same of a longer arm (an
/// aeroplane's, a boat's): what is that far off is moved by it no more.
fn orbit_most_metres(radius: f64) -> f64 {
    (0.025 * radius).max(0.15)
}

/// `LARP_FRAME_WARP_EACH_ARM`: unset or `1`, what a picture is turned about
/// is as far off as the arm told from the camera's frames (`Boom`:
/// standing or under way, on foot or in a vehicle of any kind), and where
/// that says nothing yet, as the orbits learned before it say; `0`, as
/// those say alone (for comparing).
fn arm() -> bool {
    static ARM: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ARM.get_or_init(|| {
        match std::env::var("LARP_FRAME_WARP_EACH_ARM")
            .as_deref()
            .map(str::trim)
        {
            Ok("0") => false,
            Ok("1") | Err(_) => true,
            Ok(other) => {
                tracing::warn!(
                    value = other,
                    "LARP_FRAME_WARP_EACH_ARM: expected 0 or 1; 1"
                );
                true
            }
        }
    })
}

/// `LARP_FRAME_WARP_EACH_ON_FOOT`: the share of the most a picture is
/// turned by that a camera behind a figure on foot is given, 0.1 to 1;
/// unset, the tracker's own (0.68). A camera behind a vehicle is given
/// 0.36: what the turn uncovers beside whatever stands in front of the
/// camera is as wide as the turn, and has to be made up.
fn on_foot() -> f64 {
    static ON_FOOT: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *ON_FOOT.get_or_init(|| match std::env::var("LARP_FRAME_WARP_EACH_ON_FOOT") {
        Ok(v) => match v.trim().parse::<f64>() {
            Ok(share) if (0.1..=1.0).contains(&share) => share,
            _ => {
                tracing::warn!(
                    value = v,
                    "LARP_FRAME_WARP_EACH_ON_FOOT: expected 0.1 to 1; the tracker's own"
                );
                track::ON_FOOT
            }
        },
        Err(_) => track::ON_FOOT,
    })
}

/// Where the pictures compared are written as they went on, if anywhere.
fn dump_folder() -> Option<&'static std::path::PathBuf> {
    static FOLDER: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    FOLDER
        .get_or_init(|| std::env::var_os("LARP_FRAME_WARP_EACH_DUMP").map(std::path::PathBuf::from))
        .as_ref()
}

/// Every fourth point of every fourth row of a picture read back, three bytes each.
fn sampled(read: &ReadBack) -> Option<Vec<u8>> {
    let f = read.1.Footprint;
    let mut data = std::ptr::null_mut();
    // SAFETY: the copy into the buffer has finished; the mapping spans the footprint's rows.
    unsafe {
        read.0.Map(0, None, Some(&mut data)).ok()?;
        let rows =
            std::slice::from_raw_parts(data.cast::<u8>(), f.RowPitch as usize * f.Height as usize);
        let mut out =
            Vec::with_capacity((f.Width as usize / 4 + 1) * (f.Height as usize / 4 + 1) * 3);
        for y in (0..f.Height as usize).step_by(4) {
            let row = &rows[y * f.RowPitch as usize..];
            for x in (0..f.Width as usize).step_by(4) {
                out.extend_from_slice(&row[x * 4..x * 4 + 3]);
            }
        }
        read.0.Unmap(0, None);
        Some(out)
    }
}

/// The mean difference between two pictures sampled alike, in 8-bit levels.
pub(crate) fn difference(a: &[u8], b: &[u8]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return f64::NAN;
    }
    a.iter()
        .zip(b)
        .map(|(x, y)| u64::from(x.abs_diff(*y)))
        .sum::<u64>() as f64
        / a.len() as f64
}

/// Writes a picture read back as raw rows, four bytes a point.
fn dump(read: &ReadBack, folder: &std::path::Path, name: &str) {
    let f = read.1.Footprint;
    let mut data = std::ptr::null_mut();
    // SAFETY: as in `sampled`.
    unsafe {
        if read.0.Map(0, None, Some(&mut data)).is_err() {
            return;
        }
        let rows =
            std::slice::from_raw_parts(data.cast::<u8>(), f.RowPitch as usize * f.Height as usize);
        let mut out = Vec::with_capacity(f.Width as usize * f.Height as usize * 4);
        for y in 0..f.Height as usize {
            out.extend_from_slice(&rows[y * f.RowPitch as usize..][..f.Width as usize * 4]);
        }
        read.0.Unmap(0, None);
        let order = if matches!(
            f.Format,
            DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB
        ) {
            "bgra"
        } else {
            "rgba"
        };
        let path = folder.join(format!("{name}-{}x{}-{order}.raw", f.Width, f.Height));
        if let Err(error) =
            std::fs::create_dir_all(folder).and_then(|()| std::fs::write(&path, out))
        {
            tracing::warn!(%error, path = %path.display(), "frame warp, each picture: a picture was not written");
        }
    }
}

/// Hands a picture read back to the thread that looks at it: nothing of
/// that (the reading, the writing of a file) is done where a picture is on
/// its way to the screen.
fn compare_later(c: Compared) {
    static TO: Mutex<Option<std::sync::mpsc::Sender<Compared>>> = Mutex::new(None);
    let mut to = held(&TO);
    if to.is_none() {
        let (sender, receiver) = std::sync::mpsc::channel::<Compared>();
        let spawned = std::thread::Builder::new()
            .name("frame warp: pictures read back".to_owned())
            .spawn(move || {
                // The title's own pictures of the frames looked at last, sampled.
                let mut titles: VecDeque<(u64, Vec<u8>)> = VecDeque::new();
                for c in receiver {
                    let until = Instant::now() + Duration::from_secs(5);
                    // SAFETY: our fence; a plain query.
                    while unsafe { c.fence.GetCompletedValue() } < c.value && Instant::now() < until
                    {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    // SAFETY: as above.
                    if unsafe { c.fence.GetCompletedValue() } >= c.value {
                        compared(&mut titles, &c);
                    }
                }
            });
        match spawned {
            Ok(_) => *to = Some(sender),
            Err(error) => {
                tracing::warn!(%error, "frame warp, each picture: no thread to look at the pictures read back on");
                return;
            }
        }
    }
    if let Some(sender) = to.as_ref() {
        let _ = sender.send(c);
    }
}

/// Says what came of a picture read back, whose list has run.
fn compared(titles: &mut VecDeque<(u64, Vec<u8>)>, c: &Compared) {
    {
        let (Some(came), Some(title)) = (sampled(&c.came), sampled(&c.title)) else {
            return;
        };
        let own = difference(&came, &title);
        let before = titles
            .iter()
            .find(|(frame, _)| *frame + 1 == c.frame)
            .map(|(_, t)| difference(&came, t));
        if !titles.iter().any(|(frame, _)| *frame == c.frame) {
            if titles.len() >= 4 {
                titles.pop_front();
            }
            titles.push_back((c.frame, title));
        }
        tracing::info!(
            frame = c.frame,
            place = c.place,
            pictures = c.pictures,
            from_its_frames_own = format_args!("{own:.3}"),
            from_the_frame_befores_own = format_args!("{:.3}", before.unwrap_or(f64::NAN)),
            camera_moved_deg = format_args!("{:.3}", c.moved_deg),
            turn_deg = format_args!("{:.3}", c.turn_deg),
            warped = c.warped,
            "frame warp, each picture: a picture as it came, against the title's own picture of its frame and of the \
             frame before (mean difference in 8-bit levels; 0: the same picture; NaN: not known)"
        );
        if let (Some(folder), Some(went)) = (dump_folder(), &c.went) {
            dump(
                went,
                folder,
                &format!("each-f{}-p{}of{}", c.frame, c.place, c.pictures),
            );
        }
    }
}

struct State {
    /// Handed over with the present being made, until it begins.
    pending: Option<Given>,
    frames: VecDeque<Frame>,
    bursts: Bursts,
    gpu: Option<Gpu>,
    /// The queue could not be had, or a list of ours failed: off for the run.
    failed: bool,
    counts: Counts,
    order: Order,
    /// Pictures in a row whose buffer was not of their frame's size and format.
    unlike: u32,
    last_log: Option<Instant>,
    /// How often the tracker had started anew when that was last said.
    anew_said: u64,
    said_on: bool,
}

/// The most pictures in a row that may be of another size than their frames.
const UNLIKE_MOST: u32 = 30;

// SAFETY: D3D12 objects, free-threaded, used by whoever holds the lock, and plain values.
unsafe impl Send for State {}

static STATE: Mutex<State> = Mutex::new(State {
    pending: None,
    frames: VecDeque::new(),
    bursts: Bursts {
        frame: 0,
        shown: 0,
        expected: 0,
        began_ns: 0,
        last_ns: 0,
        interval_ns: 0,
        gap_ns: 0,
        steady: 0,
    },
    gpu: None,
    failed: false,
    counts: Counts {
        pictures: 0,
        given: 0,
        other: 0,
        unsure: 0,
        warped_nvidia: 0,
        warped_own: 0,
        still: 0,
        unwarped: 0,
        laid: 0,
        other_size: 0,
        not_run: 0,
        behind: 0,
        not_written: 0,
        bare: 0,
        frames: 0,
        hook_us: 0,
        hook_us_most: 0,
        turned_own: 0,
        turned_generated: 0,
        own_deg_x100: 0,
        generated_deg_x100: 0,
        about_orbit: 0,
        radius_mm: 0,
        in_vehicle: 0,
        vehicle: 0,
        first: 0,
        by_arm: 0,
        arm_mm: 0,
        arm_unknown: 0,
        depth_grown: 0,
    },
    order: Order {
        armed: false,
        left: 0,
        until: 0,
    },
    unlike: 0,
    last_log: None,
    anew_said: 0,
    said_on: false,
});

/// Whether something is handed over with the present being made: the
/// layer leaves the interface off the picture it presents.
static GIVEN: AtomicBool = AtomicBool::new(false);
/// Off for the run ([`State::failed`]), readable without the lock.
static FAILED: AtomicBool = AtomicBool::new(false);
/// When a list of ours last went to the swap chain's queue (`super::now_ns`).
static LAST_SENT_NS: AtomicU64 = AtomicU64::new(0);
/// The last frame looked at was of an output this does not go for ([`layer_for`]).
static NOT_FOR_OUTPUT: AtomicBool = AtomicBool::new(false);

/// Whether a list of ours went to the swap chain's queue a moment ago: the
/// warp of a frame presented the old way (on the layer's queue, with the
/// same feature) waits until it has not.
pub(crate) fn recent() -> bool {
    let sent = LAST_SENT_NS.load(Ordering::Relaxed);
    sent != 0 && super::now_ns().saturating_sub(sent) < 250_000_000
}

fn fail(state: &mut State, why: &str) {
    if !state.failed {
        state.failed = true;
        FAILED.store(true, Ordering::Release);
        tracing::warn!(
            why,
            "frame warp, each picture: off for the run; the frames are presented as they always were"
        );
    }
}

// ============================================================================
// The layer's side
// ============================================================================

/// A layer to draw this frame's interface into, if Frame Warp of every
/// picture goes for a frame of `window`'s size and `format` (`stretched`:
/// the title's picture is not of the window's size): asked for and on,
/// the system swap chain's presents seen, an output the interface is
/// composed for as it is here (not HDR), and a layer free.
pub(crate) fn layer_for(
    host: &Host,
    window: [u32; 2],
    format: DXGI_FORMAT,
    stretched: bool,
) -> Option<Arc<Layer>> {
    if !super::each_picture_asked()
        || !super::active()
        || FAILED.load(Ordering::Acquire)
        || !crate::presenthook::installed()
    {
        return None;
    }
    let plain = matches!(
        format,
        DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM
    );
    let not_for_output = stretched || !plain || crate::hdr::hdr_active();
    NOT_FOR_OUTPUT.store(not_for_output, Ordering::Relaxed);
    if not_for_output {
        super::note(if stretched {
            WarpState::Stretched
        } else {
            WarpState::BlockedByFg
        });
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                stretched,
                format = format.0,
                hdr = crate::hdr::hdr_active(),
                "frame warp, each picture: not for this output (a picture of another size than the window, a format \
                 without eight bits of alpha, or HDR); the frames are presented as they always were (said once)"
            );
        }
        return None;
    }
    // What a picture is warped with is made here, where the layer prepares
    // a frame, and not where a picture is on its way to the screen.
    match super::backend() {
        Backend::StandIn => super::stand_in::prepare(format),
        Backend::Nvidia => {
            super::prepare_runtime();
            if about() != About::Camera {
                super::nearer::prepare();
            }
        }
    }
    let mut pool = held(&POOL);
    pool.retain(|l| (l.size == window && l.format == format) || Arc::strong_count(l) > 1);
    if let Some(free) = pool
        .iter()
        .find(|l| l.size == window && l.format == format && Arc::strong_count(l) == 1)
    {
        return Some(free.clone());
    }
    if pool.len() >= LAYERS {
        return None;
    }
    let texture = texture(
        host,
        window,
        format,
        D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        LAYER_REST,
    )?;
    let layer = Arc::new(Layer {
        texture,
        size: window,
        format,
    });
    pool.push(layer.clone());
    Some(layer)
}

/// Records into `list`, a list of the layer's own on its graphics queue,
/// the frame's interface into `layer`: cleared, the planes `over` the
/// title's picture blended in their order, then the layer's panel if one
/// shows. Returns whether anything is in it, and the panel's buffers,
/// which the caller keeps until the list has run.
pub(crate) fn record_layer(
    host: &Host,
    list: &ID3D12GraphicsCommandList,
    layer: &Layer,
    over: &[Over],
    window: [u32; 2],
    format: DXGI_FORMAT,
) -> (bool, Option<Vec<ID3D12Resource>>) {
    let panel_shows = crate::overlay::shown();
    if over.is_empty() {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Ordering::Relaxed) {
            tracing::info!(
                width = window[0],
                height = window[1],
                "frame warp, each picture: the title presents one picture with no plane over it; if its \
                 interface is in that picture (it is at 3840x2160), it is warped with the picture (said once)"
            );
        }
    }
    let mut laid = false;
    let mut panel = None;
    let mut read = Vec::new();
    let mut unread = Vec::new();
    for (plane, _) in over {
        let (there, from) =
            crate::barriers::bracket(plane, crate::barriers::ACCESS_SHADER_RESOURCE);
        read.extend(there);
        unread.extend(from);
    }
    let target = host.rtv(0, Some(&layer.texture), None);
    // SAFETY: an open list of the layer's; our texture in its state of rest,
    // left in it; the title's planes bracketed to where a pixel shader reads them.
    unsafe {
        crate::barriers::record_textures(list, &read);
        list.ResourceBarrier(&[super::transition(
            &layer.texture,
            LAYER_REST,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
        )]);
        list.ClearRenderTargetView(target, &[0.0; 4], None);
        for (plane, viewed) in over {
            laid |= crate::planes::record(
                host,
                list,
                &layer.texture,
                window,
                format,
                &plane.texture,
                *viewed,
                true,
            );
        }
        let mut state = D3D12_RESOURCE_STATE_RENDER_TARGET;
        if panel_shows {
            list.ResourceBarrier(&[super::transition(
                &layer.texture,
                state,
                D3D12_RESOURCE_STATE_COPY_DEST,
            )]);
            state = D3D12_RESOURCE_STATE_COPY_DEST;
            panel =
                crate::overlay::record(host, list, &layer.texture, format, window[0], window[1]);
            laid |= panel.is_some();
        }
        list.ResourceBarrier(&[super::transition(&layer.texture, state, LAYER_REST)]);
        crate::barriers::record_textures(list, &unread);
    }
    (laid, panel)
}

/// Nothing is handed over with the present being made (yet): called
/// before each frame is looked at.
pub(crate) fn withdraw() {
    NOT_FOR_OUTPUT.store(false, Ordering::Relaxed);
    if GIVEN.swap(false, Ordering::AcqRel) {
        held(&STATE).pending = None;
    }
}

/// Hands `given` over with the present the layer is about to make.
pub(crate) fn give(given: Given) {
    let mut state = held(&STATE);
    if state.failed {
        return;
    }
    if !state.said_on {
        state.said_on = true;
        tracing::info!(
            pictures_to_a_frame = given.pictures,
            width = given.size[0],
            height = given.size[1],
            format = given.format.0,
            interface_drawn = given.laid,
            warped_by = match super::backend() {
                Backend::Nvidia => "NVIDIA's runtime (nvngx_latewarp.dll), if it is there",
                Backend::StandIn =>
                    "the layer's own stand-in (LARP_FRAME_WARP_BACKEND=reproject): a turn of the picture, not Reflex 2",
            },
            turn_grows_deg_a_second = attack().map_or(0.0, f64::to_degrees),
            turned_about = match about() {
                About::Orbit => "what the camera circles",
                About::OrbitOwn =>
                    "what the camera circles, the title's own pictures alone (LARP_FRAME_WARP_EACH_ORBIT=own)",
                About::Camera => "the camera (LARP_FRAME_WARP_EACH_ORBIT=0)",
            },
            how_far_off_that_is = if arm() {
                "as the arm told from the camera's frames says, on foot and in any vehicle"
            } else {
                "as the orbits learned of a figure standing and of a vehicle say (LARP_FRAME_WARP_EACH_ARM=0)"
            },
            on_foot_share_of_the_turn = on_foot(),
            "frame warp, each picture: on; the layer presents its frames without the interface, which is laid over \
             every picture shown, after the picture's warp"
        );
    }
    state.pending = Some(given);
    GIVEN.store(true, Ordering::Release);
}

/// Whether something is handed over with the present being made: the
/// picture the layer presents then has no interface on it.
pub(crate) fn given() -> bool {
    GIVEN.load(Ordering::Acquire)
}

/// The layer's present number `number` to the proxy begins: what was
/// handed over goes with it.
pub(crate) fn layer_presents(number: u64) {
    if !GIVEN.swap(false, Ordering::AcqRel) {
        return;
    }
    let mut state = held(&STATE);
    let Some(given) = state.pending.take() else {
        return;
    };
    while state.frames.len() >= FRAMES {
        state.frames.pop_front();
    }
    state.counts.frames += 1;
    state.frames.push_back(Frame {
        number,
        given,
        seen: None,
        moved_deg: 0.0,
        shown: 0,
    });
}

/// The swap chain's buffers are about to be made again: no list of ours
/// that names one still runs, and nothing handed over is kept.
pub(crate) fn before_resize() {
    if !super::each_picture_asked() {
        return;
    }
    GIVEN.store(false, Ordering::Release);
    let mut state = held(&STATE);
    state.pending = None;
    state.frames.clear();
    state.bursts.forget();
    if let Some(gpu) = state.gpu.as_mut() {
        gpu.wait(gpu.sent, Duration::from_secs(2));
        gpu.reap();
        if unsafe { gpu.fence.GetCompletedValue() } >= gpu.sent {
            gpu.work = None;
        }
    }
}

/// What the settings menu says while every picture is warped; `None`
/// while the frames are presented as they always were.
pub(crate) fn status() -> Option<String> {
    if !super::each_picture_asked() || !super::active() {
        return None;
    }
    if FAILED.load(Ordering::Acquire) {
        return Some(said(Standing::Off));
    }
    if NOT_FOR_OUTPUT.load(Ordering::Relaxed) {
        return Some(said(Standing::NotForOutput));
    }
    let state = held(&STATE);
    if state.frames.is_empty() {
        return None;
    }
    Some(said(match super::backend() {
        Backend::Nvidia if super::latewarp_dll_path().is_none() => Standing::MissingDll,
        Backend::Nvidia if super::NGX_FAILED.load(Ordering::Relaxed) => Standing::NgxFailed,
        by => Standing::On {
            by,
            pictures: state.bursts.expected,
            steady: state.bursts.steady >= STEADY,
        },
    }))
}

/// How it stands with the pictures ([`status`]).
#[derive(Clone, Copy, Debug)]
enum Standing {
    Off,
    NotForOutput,
    MissingDll,
    NgxFailed,
    On {
        by: Backend,
        pictures: u32,
        steady: bool,
    },
}

/// That in words: the menu's row is 74 columns wide.
fn said(standing: Standing) -> String {
    match standing {
        Standing::Off => "Every picture: off for this run (see log)".to_owned(),
        Standing::NotForOutput => "Every picture: paused (HDR or a stretched picture)".to_owned(),
        Standing::MissingDll => {
            "Every picture: nvngx_latewarp.dll not found, not warped".to_owned()
        }
        Standing::NgxFailed => {
            "Every picture: NGX feature 15 failed, not warped (see log)".to_owned()
        }
        Standing::On {
            by,
            pictures,
            steady,
        } => format!(
            "{}, every picture ({pictures} a frame{})",
            match by {
                Backend::Nvidia => "NVIDIA Reflex 2 (NGX)",
                Backend::StandIn => "Test stand-in (not Reflex 2)",
            },
            if steady { "" } else { ", settling" }
        ),
    }
}

// ============================================================================
// A picture on its way to the screen
// ============================================================================

/// What is done to one picture.
struct Turn {
    target: View,
    rendered: View,
    degrees: f64,
    /// What the picture is turned about is this far from its camera,
    /// metres; 0, the camera itself.
    radius: f64,
    /// The arm the tracker tells the camera to swing on ([`arm`]), if it
    /// tells one: 0, a camera that turns about itself.
    arm: Option<f64>,
}

/// A picture is about to be presented by the system swap chain `chain`:
/// if it is of a frame handed over, it is warped (its place known for
/// sure, a turn to make, something to warp with) and the frame's interface
/// is laid over it, on the swap chain's queue, before the present.
pub(crate) fn presenting(chain: &IDXGISwapChain3, p: &Picture) {
    if !super::each_picture_asked() || FAILED.load(Ordering::Acquire) {
        return;
    }
    let Some(host) = crate::host::host() else {
        return;
    };
    let began = Instant::now();
    let mut guard = held(&STATE);
    let state = &mut *guard;
    if state.failed {
        return;
    }
    let latest = frame_of(p);
    // Frames whose pictures have all come.
    while state.frames.front().is_some_and(|f| f.number + 2 < latest) {
        state.frames.pop_front();
    }
    state.counts.pictures += 1;
    if !state.frames.iter().any(|f| f.number <= latest) {
        // Presented as it always was: the interface is on it already.
        state.bursts.picture(latest, 0, p.ns);
        state.counts.other += 1;
        log(state);
        return;
    }
    // Another system swap chain than the one before (whoever owns it made
    // it again) may present on another queue: what was sent to the old one
    // is waited for and let go.
    if let Some(old) = state.gpu.as_ref()
        && old.chain != chain.as_raw() as usize
    {
        old.wait(old.sent, Duration::from_secs(2));
        state.gpu = None;
    }
    if state.gpu.is_none() {
        state.gpu = Gpu::new(host, chain);
    }
    let Some(gpu) = state.gpu.as_mut() else {
        fail(
            state,
            "the queue the system swap chain presents on is not known",
        );
        return;
    };
    // Which frame the picture is of: the newest the card has written (on
    // the layer's own queue our list is behind the frame's in any case).
    // Its things are read on this queue without a wait.
    let foreign = gpu.foreign;
    let known: Vec<Known> = state
        .frames
        .iter()
        .map(|f| Known {
            number: f.number,
            pictures: f.given.pictures,
            shown: f.shown,
            written: !foreign || written(&f.given),
        })
        .collect();
    let (index, held_up) = match frame_for(&known, latest) {
        Of::Its(index) => (index, false),
        Of::Unwritten(Some(index)) => (index, true),
        Of::Unwritten(None) => {
            state.bursts.picture(latest, 0, p.ns);
            state.counts.given += 1;
            state.counts.not_written += 1;
            state.counts.bare += 1;
            log(state);
            return;
        }
        Of::Other => {
            state.bursts.picture(latest, 0, p.ns);
            state.counts.other += 1;
            log(state);
            return;
        }
    };
    state.counts.given += 1;
    let placed = if held_up {
        // Of a frame the card has not written: the newest written frame's
        // interface goes over it, and it is not warped.
        state.counts.not_written += 1;
        let expected = known
            .iter()
            .find(|f| f.number == latest)
            .map_or(0, |f| f.pictures);
        let mut placed = state.bursts.picture(latest, expected, p.ns);
        placed.sure = false;
        placed
    } else {
        let frame = &mut state.frames[index];
        frame.shown += 1;
        if frame.number != latest {
            state.counts.behind += 1;
        }
        state
            .bursts
            .picture(frame.number, frame.given.pictures, p.ns)
    };
    let number = state.frames[index].number;
    if !placed.sure {
        state.counts.unsure += 1;
    }
    let own = placed.place + 1 == placed.pictures;
    let frame = &mut state.frames[index];
    // The tracker learns from a frame at its first picture, sure or not;
    // not from a frame another frame's picture was taken for.
    let turn = if !held_up && super::active() {
        turn_for(frame, &placed, own)
    } else {
        None
    };
    let moved_deg = frame.moved_deg;
    let given = &frame.given;
    if placed.sure && turn.is_none() {
        state.counts.still += 1;
    }
    let compare = given.picture.is_some() && state.order.wants(number, &placed, moved_deg);
    if turn.is_none() && !given.laid && !compare {
        log(state);
        return;
    }
    // SAFETY: the system swap chain, alive through its present; plain queries.
    let back = unsafe { chain.GetBuffer::<ID3D12Resource>(chain.GetCurrentBackBufferIndex()) };
    let Ok(back) = back else {
        state.counts.not_run += 1;
        fail(state, "the system swap chain did not give its buffer");
        return;
    };
    // SAFETY: a live resource; a plain query.
    let desc = unsafe { back.GetDesc() };
    if [desc.Width as u32, desc.Height] != given.size || desc.Format != given.format {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                buffer = ?(desc.Width, desc.Height, desc.Format.0),
                frame = ?(given.size, given.format.0),
                "frame warp, each picture: the system swap chain's buffer is not of the frame's size and format; such \
                 pictures are left as they are (said once)"
            );
        }
        state.counts.other_size += 1;
        // Such a picture goes out without the interface: for a moment while
        // a window changes its size, and no longer than that.
        state.unlike += 1;
        if state.unlike > UNLIKE_MOST {
            fail(
                state,
                "the system swap chain's buffers stay of another size or format than the frames",
            );
            return;
        }
        log(state);
        return;
    }
    state.unlike = 0;
    // The layer's views of render targets are kept by the object's address
    // (`Host::rtv`), and whoever owns the system swap chain may make its
    // buffers again without the layer's knowing: a buffer not seen before
    // may stand where another stood.
    if !marked(&back) {
        crate::host::invalidate_target_views();
    }
    let backend = super::backend();
    let work = match (&turn, backend) {
        // NVIDIA's runtime is asked for only where it is.
        (Some(_), Backend::Nvidia) if super::latewarp_dll_path().is_none() => None,
        (Some(_), _) => gpu.work(host, given.size, given.format),
        (None, _) => None,
    };
    let (size, format) = (given.size, given.format);
    let mut warped = None;
    let mut output = None;
    let (mut came, mut title, mut went) = (None, None, None);
    let mut depth_grown = false;
    let ran = gpu.run(host, |list| {
        let mut at = D3D12_RESOURCE_STATE_PRESENT;
        let to = |at: &mut D3D12_RESOURCE_STATES, next: D3D12_RESOURCE_STATES| {
            if *at != next {
                // SAFETY: an open list of ours and the swap chain's current
                // buffer, in the state the list left it in.
                unsafe { list.ResourceBarrier(&[super::transition(&back, *at, next)]) };
                *at = next;
            }
        };
        // SAFETY: an open list of ours on the swap chain's queue, behind
        // what wrote the buffer; the buffer, presentable before and after;
        // textures of ours in their states of rest, left in them; the
        // frame's depth and layer, written before this list runs.
        unsafe {
            if compare && let Some(picture) = &given.picture {
                to(&mut at, D3D12_RESOURCE_STATE_COPY_SOURCE);
                came = crate::capture::read_back(&host.device, list, &back);
                title = crate::capture::read_back(&host.device, list, picture);
            }
            if let (Some(turn), Some(work)) = (&turn, &work) {
                to(&mut at, D3D12_RESOURCE_STATE_COPY_SOURCE);
                list.CopyResource(work, &back);
                match backend {
                    Backend::Nvidia => {
                        let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
                        list.ResourceBarrier(&[super::transition(
                            work,
                            D3D12_RESOURCE_STATE_COPY_DEST,
                            read,
                        )]);
                        // Turned about what the camera circles, a
                        // picture is moved by its depth: the near of it
                        // is grown first (`super::nearer`).
                        let grown = (about() != About::Camera)
                            .then(|| {
                                super::nearer::record(
                                    host,
                                    list,
                                    &given.depth,
                                    given.depth_size,
                                    given.depth_inverted,
                                )
                            })
                            .flatten();
                        depth_grown = grown.is_some();
                        let out = super::record_picture(
                            host,
                            list,
                            &super::Picture {
                                color: work,
                                size,
                                format,
                                depth: grown.as_ref().unwrap_or(&given.depth),
                                depth_size: given.depth_size,
                                depth_inverted: given.depth_inverted,
                                rendered: &turn.rendered,
                                target: &turn.target,
                            },
                        );
                        if let Some(out) = out {
                            to(&mut at, D3D12_RESOURCE_STATE_COPY_DEST);
                            list.CopyResource(&back, &out);
                            output = Some(out);
                            warped = Some(Backend::Nvidia);
                        }
                        list.ResourceBarrier(&[super::transition(
                            work,
                            read,
                            D3D12_RESOURCE_STATE_COPY_DEST,
                        )]);
                    }
                    Backend::StandIn => {
                        let read = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
                        list.ResourceBarrier(&[super::transition(
                            work,
                            D3D12_RESOURCE_STATE_COPY_DEST,
                            read,
                        )]);
                        to(&mut at, D3D12_RESOURCE_STATE_RENDER_TARGET);
                        if super::stand_in::record(
                            host,
                            list,
                            &back,
                            size,
                            format,
                            work,
                            &turn.target,
                            &turn.rendered,
                        ) {
                            warped = Some(Backend::StandIn);
                        }
                        list.ResourceBarrier(&[super::transition(
                            work,
                            read,
                            D3D12_RESOURCE_STATE_COPY_DEST,
                        )]);
                    }
                }
            }
            if given.laid {
                to(&mut at, D3D12_RESOURCE_STATE_RENDER_TARGET);
                crate::planes::record(
                    host,
                    list,
                    &back,
                    size,
                    format,
                    &given.layer.texture,
                    format,
                    true,
                );
            }
            if compare && dump_folder().is_some() {
                to(&mut at, D3D12_RESOURCE_STATE_COPY_SOURCE);
                went = crate::capture::read_back(&host.device, list, &back);
            }
            to(&mut at, D3D12_RESOURCE_STATE_PRESENT);
        }
    });
    // Nothing of the swap chain's is kept past this call.
    drop(back);
    if !ran {
        state.counts.not_run += 1;
        // The picture goes out as it came: without the interface. Once is
        // a flicker; the frames after it are presented as they always were.
        fail(state, "a list for a picture did not run");
        return;
    }
    LAST_SENT_NS.store(super::now_ns(), Ordering::Relaxed);
    let sent = gpu.sent;
    gpu.retiring.push((
        sent,
        Box::new((
            given.layer.clone(),
            given.keep.clone(),
            given.depth.clone(),
            given.picture.clone(),
            work,
            output,
        )),
    ));
    if let (Some(came), Some(title)) = (came, title) {
        compare_later(Compared {
            fence: gpu.fence.clone(),
            value: sent,
            frame: number,
            place: placed.place,
            pictures: placed.pictures,
            moved_deg,
            turn_deg: turn.as_ref().map_or(0.0, |t| t.degrees),
            warped: warped.is_some(),
            came,
            title,
            went,
        });
    }
    match warped {
        Some(Backend::Nvidia) => {
            state.counts.warped_nvidia += 1;
            state.counts.depth_grown += u64::from(depth_grown);
        }
        Some(Backend::StandIn) => {
            state.counts.warped_own += 1;
        }
        None if turn.is_some() => state.counts.unwarped += 1,
        None => {}
    }
    if let Some(turn) = &turn {
        let hundredths = (turn.degrees * 100.0).round() as u64;
        if own {
            state.counts.turned_own += 1;
            state.counts.own_deg_x100 += hundredths;
        } else {
            state.counts.turned_generated += 1;
            state.counts.generated_deg_x100 += hundredths;
        }
        if turn.radius > 0.0 {
            state.counts.about_orbit += 1;
            state.counts.radius_mm = (turn.radius * 1000.0).round() as u64;
            state.counts.in_vehicle += u64::from(given.consumed.vehicle);
        }
        state.counts.vehicle += u64::from(given.consumed.vehicle && !given.consumed.first);
        state.counts.first += u64::from(given.consumed.first);
        match turn.arm {
            Some(arm) => {
                state.counts.by_arm += 1;
                state.counts.arm_mm = (arm * 1000.0).round() as u64;
            }
            None => state.counts.arm_unknown += 1,
        }
    }
    state.counts.laid += u64::from(given.laid);
    let us = began.elapsed().as_micros() as u64;
    state.counts.hook_us += us;
    state.counts.hook_us_most = state.counts.hook_us_most.max(us);
    log(state);
}

/// Whether `buffer`, one of the system swap chain's, was seen before: it
/// carries a mark of ours from then on.
fn marked(buffer: &ID3D12Resource) -> bool {
    /// Private data of ours on a buffer seen.
    const MARK: windows::core::GUID =
        windows::core::GUID::from_u128(0x6c617270_6677_4561_6368_627566666572);
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: a live resource; four bytes of ours read into and written from.
    unsafe {
        if buffer
            .GetPrivateData(
                &MARK,
                &mut size,
                Some(std::ptr::from_mut(&mut value).cast()),
            )
            .is_ok()
            && value == 1
        {
            return true;
        }
        value = 1;
        let _ = buffer.SetPrivateData(
            &MARK,
            size_of::<u32>() as u32,
            Some(std::ptr::from_ref(&value).cast()),
        );
    }
    false
}

/// The turn for a picture of `frame`: the camera it was drawn with and the
/// one to show it with. `None` if its place is not known for sure, if the
/// frame is one nothing is aimed from (the first, a cut), or if there is
/// next to nothing to turn by.
fn turn_for(frame: &mut Frame, placed: &Placed, own: bool) -> Option<Turn> {
    let given = &frame.given;
    let now = super::now_ns();
    let delay = (f32::from_bits(super::INPUT_DELAY_MS_BITS.load(Ordering::Relaxed)) as f64
        * 1_000_000.0) as u64;
    let c = given.consumed;
    static TRACKER: Mutex<Option<Tracker>> = Mutex::new(None);
    let mut tracker = held(&TRACKER);
    let tracker = tracker.get_or_insert_with(Tracker::new);
    // Learned from once, at the frame's first picture, whatever its place.
    let seen = *frame.seen.get_or_insert_with(|| {
        let reset = given.reset
            || super::look_locked()
            || c.generation != super::GENERATION.load(Ordering::Acquire)
            || c.first != super::FIRST_PERSON.load(Ordering::Relaxed)
            || c.vehicle != super::VEHICLE.load(Ordering::Relaxed);
        tracker.observe(&given.view, c, reset)
    });
    frame.moved_deg = seen.map_or(0.0, |s| s.observed[0].hypot(s.observed[1]).to_degrees());
    let seen = seen?;
    if !placed.sure {
        // It is shown as it came: the next turn grows from nothing.
        tracker.shown = [0.0; 2];
        return None;
    }
    let share = if own {
        Share::OWN
    } else {
        Share::of(
            placed.place,
            placed.pictures,
            placed.apart_ns,
            placed.gap_ns,
        )
    };
    // From one picture to the next on the screen.
    let apart = if placed.apart_ns != 0 {
        placed.apart_ns
    } else {
        seen.dt / u64::from(placed.pictures.max(1))
    };
    let hold = attack().map(|a_second| track::Hold {
        step: a_second * apart as f64 * 1e-9,
        apart,
        pictures: placed.pictures.max(1),
    });
    tracker.on_foot = on_foot();
    let pred = {
        let pose = super::POSE.lock().unwrap_or_else(|e| e.into_inner());
        tracker.aim(&pose.input(), &seen, now, delay, share, hold)
    };
    let [yaw, pitch] = pred.turn;
    let degrees = yaw.hypot(pitch).to_degrees();
    if own {
        // Until a picture of the frame is warped (`super::record_picture`).
        super::note(if super::NGX_FAILED.load(Ordering::Relaxed) {
            WarpState::NgxFailed
        } else if pred.trusted || c.mouse_ts == 0 {
            WarpState::Ready
        } else {
            WarpState::CalibratingMouse
        });
        super::LAST_AGE_MS_X10.store((pred.age_ms * 10.0).round() as u32, Ordering::Relaxed);
        super::LAST_WARP_DEG_X100.store((degrees * 100.0).round() as u32, Ordering::Relaxed);
    }
    if super::TRACE.load(Ordering::Relaxed) {
        tracing::info!(
            place = placed.place,
            pictures = placed.pictures,
            part = share.part,
            earlier_us = share.earlier / 1000,
            observed = ?pred.observed,
            raw = ?pred.raw,
            applied = ?pred.turn,
            next_frame_residual = ?pred.error,
            newer = pred.newer,
            age_ms = pred.age_ms,
            radius = pred.radius,
            radius_kept = pred.radius_kept,
            arm = ?pred.arm,
            arm_frames = pred.arm_frames,
            first = c.first,
            vehicle = c.vehicle,
            "frame warp, each picture: camera trace (radians)"
        );
    }
    if degrees < 0.02 {
        return None;
    }
    let rendered = pred.drawn?;
    // What a picture is turned about. About its camera, it carries
    // whoever stands in front of the camera with it: the figure the camera
    // circles is seen to shift whenever the turn changes (in play, at 60
    // frames a second with a mouse: on a turn round, and on a plain stop).
    // About what the camera circles the figure stays and the rest turns
    // behind it, which takes the picture's depth: NVIDIA's runtime then
    // leaves the figure's outline speckled (the depth is not anti-aliased;
    // seen in pictures dumped at 2560x1440), and a picture frame generation
    // made is moved by the depth of the frame it leads to, its own not
    // being known (not looked at in a picture). With the title's own
    // pictures alone turned so, the two kinds shown in turn flicker.
    let radius = match about() {
        About::Camera => 0.0,
        About::OrbitOwn if own => pred.radius,
        About::OrbitOwn => 0.0,
        // The arm told from the camera's frames where it tells one: the
        // orbits learn of a figure standing, or in the frames after one the
        // hand left the camera alone in, and in play knew nothing for minutes
        // on end (boats, aeroplanes: the vehicle shifted with every turn).
        About::Orbit if arm() => pred.arm.unwrap_or(pred.radius_kept),
        About::Orbit => pred.radius_kept,
    };
    Some(Turn {
        target: super::orbit_view_within(&rendered, yaw, pitch, radius, orbit_most_metres(radius)),
        rendered,
        degrees,
        radius,
        arm: pred.arm.filter(|_| arm() && about() == About::Orbit),
    })
}

/// What was done, every few seconds.
fn log(state: &mut State) {
    let now = Instant::now();
    let Some(last) = state.last_log else {
        state.last_log = Some(now);
        return;
    };
    if now.duration_since(last) < Duration::from_secs(5) {
        return;
    }
    state.last_log = Some(now);
    let c = std::mem::take(&mut state.counts);
    let worked = c.laid.max(c.warped_nvidia + c.warped_own).max(1);
    let mean = |sum: u64, of: u64| sum as f64 / 100.0 / of.max(1) as f64;
    tracing::info!(
        pictures = c.pictures,
        frames_handed_over = c.frames,
        of_frames_handed_over = c.given,
        of_other_frames = c.other,
        place_not_sure = c.unsure,
        warped_by_nvidia = c.warped_nvidia,
        turned_about_what_the_camera_circles = c.about_orbit,
        of_them_in_a_vehicle = c.in_vehicle,
        radius_m = format_args!("{:.2}", c.radius_mm as f64 / 1000.0),
        turned_in_a_vehicle = c.vehicle,
        turned_in_the_first_person = c.first,
        by_the_arm_told_from_the_cameras_frames = c.by_arm,
        arm_m = format_args!("{:.2}", c.arm_mm as f64 / 1000.0),
        no_arm_told_yet = c.arm_unknown,
        tracker_started_anew = {
            let anew = track::STARTED_ANEW.load(Ordering::Relaxed);
            anew - std::mem::replace(&mut state.anew_said, anew)
        },
        depth_grown = c.depth_grown,
        warped_by_the_layers_own = c.warped_own,
        nothing_to_turn_by = c.still,
        a_turn_but_no_warp = c.unwarped,
        interface_laid = c.laid,
        of_another_size = c.other_size,
        not_run = c.not_run,
        of_the_frame_before_the_layers_latest = c.behind,
        of_a_frame_not_written_yet = c.not_written,
        left_bare = c.bare,
        pictures_to_a_frame = state.bursts.expected,
        frames_steady = state.bursts.steady,
        apart_us = state.bursts.interval_ns / u64::from(state.bursts.expected.max(1)) / 1000,
        gap_us = state.bursts.gap_ns / 1000,
        turned_the_titles_own = c.turned_own,
        turned_generated = c.turned_generated,
        mean_turn_deg_the_titles_own = format_args!("{:.3}", mean(c.own_deg_x100, c.turned_own)),
        mean_turn_deg_generated =
            format_args!("{:.3}", mean(c.generated_deg_x100, c.turned_generated)),
        hook_us = format_args!("{}/{}", c.hook_us / worked, c.hook_us_most),
        "frame warp, each picture: the last seconds (hook_us: mean/most on the presenting thread)"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;

    #[test]
    fn what_the_menu_says_fits_its_row_and_claims_no_warp_there_is_not() {
        let on = |by| Standing::On {
            by,
            pictures: 6,
            steady: false,
        };
        for standing in [
            Standing::Off,
            Standing::NotForOutput,
            Standing::MissingDll,
            Standing::NgxFailed,
            on(Backend::Nvidia),
            on(Backend::StandIn),
        ] {
            let text = said(standing);
            assert!(text.chars().count() <= 74, "{text}");
            let claims = text.starts_with("NVIDIA Reflex 2");
            let is = matches!(
                standing,
                Standing::On {
                    by: Backend::Nvidia,
                    ..
                }
            );
            assert_eq!(claims, is, "{text}");
        }
    }

    fn picture(proxy: u64, inside: bool, own_thread: bool) -> Picture {
        Picture {
            ns: 0,
            thread: if own_thread { 1 } else { 2 },
            proxy,
            proxy_ns: 0,
            inside,
            own_thread,
            frame: 0,
            buffer: 0,
            sync: 0,
            flags: 0,
            present1: false,
        }
    }

    #[test]
    fn a_picture_is_of_the_layers_latest_present_or_the_tail_of_the_one_before() {
        // From Streamline's thread, after the layer's present returned.
        assert_eq!(frame_of(&picture(7, false, false)), 7);
        // From Streamline's thread while the layer is inside its next present.
        assert_eq!(frame_of(&picture(8, true, false)), 7);
        // Made by the layer's own present, on its thread (DLSS-G off for it).
        assert_eq!(frame_of(&picture(8, true, true)), 8);
        assert_eq!(frame_of(&picture(0, true, false)), 0);
    }

    /// Two pictures to a frame, 0.3 ms apart, a frame every 33 ms: as read
    /// on the machine this was written on.
    #[test]
    fn pictures_presented_together_are_placed_once_the_count_has_held() {
        let mut bursts = Bursts::default();
        let mut placed = Vec::new();
        for frame in 1..=8u64 {
            let at = frame * 33 * MS;
            placed.push((frame, bursts.picture(frame, 2, at)));
            placed.push((frame, bursts.picture(frame, 2, at + 300_000)));
        }
        for (frame, p) in &placed {
            // The first frame is not known to follow one: sure once three whole frames lie behind.
            assert_eq!(p.sure, *frame >= 4, "frame {frame}: {p:?}");
            assert_eq!(p.pictures, 2);
        }
        let (_, first) = placed[14];
        let (_, second) = placed[15];
        assert_eq!((first.place, second.place), (0, 1));
        assert_eq!(first.apart_ns, 33 * MS / 2);
        assert_eq!(second.gap_ns, 300_000);
        // The generated one is aimed that much earlier than the title's own.
        let share = Share::of(first.place, first.pictures, first.apart_ns, first.gap_ns);
        assert_eq!(share.earlier, 33 * MS / 2 - 300_000);
        assert_eq!(
            Share::of(
                second.place,
                second.pictures,
                second.apart_ns,
                second.gap_ns
            ),
            Share::OWN
        );
    }

    #[test]
    fn a_frame_shown_as_fewer_or_more_pictures_unsettles_the_count() {
        let mut bursts = Bursts::default();
        let mut at = 0;
        let mut frame = 0;
        let mut whole = |bursts: &mut Bursts, pictures: u32| {
            frame += 1;
            at += 16 * MS;
            (0..pictures)
                .map(|i| bursts.picture(frame, 3, at + u64::from(i) * 200_000))
                .collect::<Vec<_>>()
        };
        for _ in 0..6 {
            whole(&mut bursts, 3);
        }
        assert!(whole(&mut bursts, 3).iter().all(|p| p.sure));
        // One picture too few: known only when the next frame's first comes.
        assert!(whole(&mut bursts, 2).iter().all(|p| p.sure));
        assert!(whole(&mut bursts, 3).iter().all(|p| !p.sure));
        for _ in 0..2 {
            assert!(whole(&mut bursts, 3).iter().all(|p| !p.sure));
        }
        assert!(whole(&mut bursts, 3).iter().all(|p| p.sure));
        // One too many: the one past the count is not sure, nor the frames after.
        let more = whole(&mut bursts, 4);
        assert!(more[..3].iter().all(|p| p.sure) && !more[3].sure && more[3].place == 3);
        assert!(whole(&mut bursts, 3).iter().all(|p| !p.sure));
    }

    #[test]
    fn a_frame_nothing_was_handed_over_with_or_a_gap_in_the_frames_unsettles_the_count() {
        let mut bursts = Bursts::default();
        for frame in 1..=6u64 {
            bursts.picture(frame, 2, frame * 20 * MS);
            bursts.picture(frame, 2, frame * 20 * MS + 250_000);
        }
        assert!(bursts.picture(7, 2, 7 * 20 * MS).sure);
        assert!(bursts.picture(7, 2, 7 * 20 * MS + 250_000).sure);
        // A frame presented as it always was: one picture, nothing expected.
        let plain = bursts.picture(8, 0, 8 * 20 * MS);
        assert!(!plain.sure && plain.pictures == 0 && plain.apart_ns == 0);
        assert!(!bursts.picture(9, 2, 9 * 20 * MS).sure);
        // A present of the layer's that no picture came for.
        let mut bursts = Bursts::default();
        for frame in 1..=6u64 {
            bursts.picture(frame, 2, frame * 20 * MS);
            bursts.picture(frame, 2, frame * 20 * MS + 250_000);
        }
        assert!(!bursts.picture(8, 2, 8 * 20 * MS).sure);
    }

    #[test]
    fn two_pictures_differ_by_the_mean_of_their_levels_apart() {
        assert_eq!(difference(&[10, 20, 30, 40], &[10, 20, 30, 40]), 0.0);
        assert_eq!(difference(&[0, 0, 0, 255], &[4, 0, 8, 251]), 4.0);
        assert!(difference(&[1, 2], &[1]).is_nan());
    }

    #[test]
    fn frames_are_compared_two_in_a_row_and_only_from_a_frame_that_moved() {
        let sure = |place| Placed {
            place,
            pictures: 2,
            sure: true,
            apart_ns: 0,
            gap_ns: 0,
        };
        let mut order = Order {
            armed: true,
            left: 3,
            until: 0,
        };
        // A frame that did not move begins nothing; nor does a frame's second picture.
        assert!(!order.wants(100, &sure(0), 0.0));
        assert!(!order.wants(100, &sure(1), 1.0));
        // One that moved begins a pair: both its pictures and both of the next frame's.
        assert!(order.wants(101, &sure(0), 1.0) && order.wants(101, &sure(1), 1.0));
        assert!(order.wants(102, &sure(0), 0.0) && order.wants(102, &sure(1), 0.0));
        // Then nothing for a while, and nothing from a picture whose place is not known.
        assert!(!order.wants(103, &sure(0), 1.0));
        assert!(!order.wants(
            140,
            &Placed {
                sure: false,
                ..sure(0)
            },
            1.0
        ));
        // The third frame is the last.
        assert!(order.wants(140, &sure(0), 1.0) && order.wants(140, &sure(1), 1.0));
        assert!(!order.wants(141, &sure(0), 1.0));
    }

    #[test]
    fn pictures_presented_at_their_own_times_are_aimed_at_their_own_now() {
        let mut bursts = Bursts::default();
        let mut last = None;
        for frame in 1..=8u64 {
            let at = frame * 20 * MS;
            bursts.picture(frame, 2, at);
            last = Some(bursts.picture(frame, 2, at + 10 * MS));
        }
        let second = last.unwrap();
        assert!(second.sure);
        assert_eq!(Share::of(0, 2, second.apart_ns, second.gap_ns).earlier, 0);
    }
    fn known(number: u64, shown: u32, written: bool) -> Known {
        Known {
            number,
            pictures: 3,
            shown,
            written,
        }
    }

    #[test]
    fn a_picture_is_of_the_layers_latest_present_with_the_card_idle() {
        let frames = [known(6, 3, true), known(7, 0, true)];
        assert_eq!(frame_for(&frames, 7), Of::Its(1));
        let frames = [known(6, 3, true), known(7, 2, true)];
        assert_eq!(frame_for(&frames, 7), Of::Its(1));
    }

    #[test]
    fn a_picture_is_of_the_frame_before_while_the_card_has_not_written_the_latest() {
        // The card behind the layer: the layer has presented 7, the card
        // has written 6, two of whose pictures are still to come.
        let frames = [known(5, 3, true), known(6, 1, true), known(7, 0, false)];
        assert_eq!(frame_for(&frames, 7), Of::Its(1));
        let frames = [known(5, 3, true), known(6, 2, true), known(7, 0, false)];
        assert_eq!(frame_for(&frames, 7), Of::Its(1));
        // Written since: the next picture is the latest's first.
        let frames = [known(5, 3, true), known(6, 3, true), known(7, 0, true)];
        assert_eq!(frame_for(&frames, 7), Of::Its(2));
    }

    #[test]
    fn a_whole_frame_gets_no_more_pictures() {
        // 6 has been shown whole and 7 is not written: the picture is 7's,
        // which only 6's interface is there for.
        let frames = [known(6, 3, true), known(7, 0, false)];
        assert_eq!(frame_for(&frames, 7), Of::Unwritten(Some(0)));
        let frames = [known(7, 0, false)];
        assert_eq!(frame_for(&frames, 7), Of::Unwritten(None));
    }

    #[test]
    fn a_frame_not_handed_over_is_left_alone() {
        // 7 was presented as it always was; 6 has been shown whole.
        let frames = [known(6, 3, true)];
        assert_eq!(frame_for(&frames, 7), Of::Other);
        // 6's last pictures are still coming under it.
        let frames = [known(6, 1, true)];
        assert_eq!(frame_for(&frames, 7), Of::Its(0));
        // Two presents back is too far.
        let frames = [known(5, 1, true)];
        assert_eq!(frame_for(&frames, 7), Of::Other);
    }
}
