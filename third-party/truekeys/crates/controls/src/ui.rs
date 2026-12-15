//! The trigger pressure meter on the game's own UI: our movie (assets/meter/truekeys_meter.gfx,
//! tools/build_meter_movie.py) loaded into the game's movie store, given a view on a UI scene of its
//! own (the game advances it every frame) and put in the game's movie draw list while the
//! pressure key is held. The picture is drawn by the movie's `tk_draw` (meter.rs lays it out).
//!
//! What the game does, as read in the supported build:
//! * Movie store (a streaming module, the static object at `STORE`, vtable `STORE_VTABLE`): slot 3
//!   (`0x144033BD0`) loads a movie the way we do: `memory:$ptr,len,0:name` (`MEMORY_URL`), the
//!   definition from the store's loader (`*(store+0xB8)`: impl `+8`, flags `+0x18`,
//!   `CREATE_MOVIE`), kept in the slot's entry `+8` (`REF_ASSIGN`, `STORE_ENTRY`). Slot 28
//!   (`ADD_SLOT`) makes a slot for a name hash (`HASH_NS` 1, the movie namespace); a full store
//!   (free list `+0x58` = -2) would stop the game, so it is checked first.
//! * A view (`VIEW_CTOR`, 0x1100 bytes from `GAME_ALLOC`, as `0x14059D4B0` does) is made from a
//!   movie reference `[hash, handle, flags]`. A request's handle starts at 0x0FFFFFFF and is found
//!   through streaming, which knows nothing of our slot (the view never loads: run 101), so ours
//!   is the resolved one: the streaming index (`u32 store+8` + slot, `0x144D9EDB0`) | 0x50000000
//!   and 16-byte-aligned view parameters (pos, extent `+0x10`, scaled extent `+0x18`, hash `+0x20`,
//!   flags `+0x24`).
//! * UI scenes (`SCENE_MGR`): a scene of ours (`SCENE_CTOR`, `SCENE_SET_VIEW` = scene `+0x1328`,
//!   `SCENE_ADD`) advances the view; it is ready once its movie has a root (view `+0xC0` -> `+0x18`,
//!   vtable `ROOT_VTABLE`).
//! * The draw list: a movie component (`COMP_CTOR`, view `+0x78`, order `+0x58`) registered
//!   (`DRAW_REGISTER`) is drawn every frame until unregistered (`DRAW_UNREGISTER`). It is only
//!   in the list while the meter shows (a full-screen movie left there can get in the way of
//!   other screens, e.g. a scope).
//! * ActionScript: the view's movie root (`*(*(view+0xC0)+0x18)`, vtable `ROOT_VTABLE`) slot
//!   `+0x1C8` invokes a method by path with GFx values (48 bytes: kind `+0x18`, data `+0x20`;
//!   6 = string, a `char*`), under the scene manager's lock (`+0x1420`).
//!
//! Movies are never released (only hidden): the meter loads once, the first time it is used.
#![cfg_attr(test, allow(dead_code))]

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

const STORE: usize = 0x0AB4_2F70;
const STORE_VTABLE: usize = 0x0656_89A0;
const SCENE_MGR: usize = 0x0999_ABA0;
const ROOT_VTABLE: usize = 0x0663_E450;

const GAME_ALLOC: usize = 0x04F9_7130;
const MEMORY_URL: usize = 0x014E_7EB0;
const CREATE_MOVIE: usize = 0x05A9_9D30;
const HASH_NS: usize = 0x04FC_1290;
const ADD_SLOT: usize = 0x0198_D1D0;
const STORE_ENTRY: usize = 0x0003_B530;
const REF_ASSIGN: usize = 0x05F0_0D80;
const VIEW_CTOR: usize = 0x0059_D520;
const SCENE_FIND: usize = 0x05A3_5620;
const SCENE_CTOR: usize = 0x01CB_FCD0;
const SCENE_SET_VIEW: usize = 0x0059_CAB0;
const SCENE_ADD: usize = 0x01B1_7990;
const COMP_CTOR: usize = 0x019C_36E0;
const DRAW_REGISTER: usize = 0x0102_D7C0;
const DRAW_UNREGISTER: usize = 0x0102_D8E0;
const LOCK_ENTER: usize = 0x0000_4B40;
const LOCK_LEAVE: usize = 0x04D9_DAB0;
const VALUE_RELEASE: usize = 0x00EA_EC00;
const INVOKE: usize = 0x045F_7ED0;

/// Each function's first bytes in the supported build: nothing is called unless all match.
const PROLOGUES: [(usize, [u8; 10]); 19] = [
    (GAME_ALLOC, [0xba, 0x10, 0x00, 0x00, 0x00, 0xe9, 0x36, 0x50, 0xe0, 0xff]),
    (MEMORY_URL, [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83]),
    (CREATE_MOVIE, [0x4d, 0x85, 0xc0, 0x74, 0x1d, 0x41, 0x80, 0x38, 0x00, 0x74]),
    (HASH_NS, [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57]),
    (ADD_SLOT, [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x4c, 0x89, 0xce]),
    (STORE_ENTRY, [0x81, 0xe2, 0xff, 0xff, 0x3f, 0x00, 0x41, 0xb8, 0xff, 0xff]),
    (REF_ASSIGN, [0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x89, 0xc8, 0x48]),
    (VIEW_CTOR, [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8d, 0x05]),
    (SCENE_FIND, [0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x89, 0xcf, 0x8b]),
    (SCENE_CTOR, [0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x38, 0x48]),
    (SCENE_SET_VIEW, [0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x89, 0x91, 0x28]),
    (SCENE_ADD, [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57]),
    (COMP_CTOR, [0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x89, 0xce, 0xe8]),
    (DRAW_REGISTER, [0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x38, 0x48]),
    (DRAW_UNREGISTER, [0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x89, 0xce, 0x48]),
    (LOCK_ENTER, [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83]),
    (LOCK_LEAVE, [0x48, 0x8b, 0x01, 0xff, 0x49, 0x10, 0x75, 0x2a, 0x49, 0xb8]),
    (VALUE_RELEASE, [0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0xb8, 0x8f, 0x00, 0x00]),
    (INVOKE, [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57]),
];

static MOVIE: &[u8] = include_bytes!("../../../assets/meter/truekeys_meter.gfx");
const NAME: &[u8] = b"truekeys_meter\0";
/// Our scene's id ("TKM1").
const SCENE_ID: u32 = 0x544B_4D31;
/// View flags, as the game's own requests use them (6, | 0x80).
const VIEW_FLAGS: u32 = 0x86;
/// How long the view may take to be ready before the meter gives up (ms).
const READY_MS: u64 = 10_000;
/// Methods tried in turn until one works (the path the root takes for its own methods).
const PATHS: [&[u8]; 3] = [b"root.tk_draw\0", b"tk_draw\0", b"_root.tk_draw\0"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stage {
    /// Not loaded yet (nothing done until the meter is first wanted).
    Idle,
    /// Loaded, waiting for the view to be ready (since, ms).
    Waiting(u64),
    Ready,
    /// Something didn't match or work: no meter this run (logged once).
    Failed,
}

pub struct Meter {
    stage: Stage,
    view: usize,
    comp: usize,
    registered: bool,
    /// The picture last sent (to send only changes).
    shown: String,
    path: Option<usize>,
    size: (f32, f32),
    /// The movie reference and store slot (for the log when the view never gets ready).
    reference: usize,
    slot: u32,
}

#[repr(C, align(16))]
struct ViewParams([u32; 16]);

/// A GFx value (48 bytes).
#[repr(C)]
struct Value {
    head: [u64; 2],
    object: usize,
    kind: u32,
    _pad: u32,
    data: u64,
    _pad2: u64,
}

impl Value {
    fn undefined() -> Self {
        Value { head: [u64::MAX; 2], object: 0, kind: 0, _pad: 0, data: 0, _pad2: 0 }
    }
}

impl Default for Meter {
    fn default() -> Self {
        Meter { stage: Stage::Idle, view: 0, comp: 0, registered: false, shown: String::new(), path: None, size: (0.0, 0.0), reference: 0, slot: 0 }
    }
}

unsafe fn f<T: Copy>(base: usize, rva: usize) -> T {
    debug_assert_eq!(core::mem::size_of::<T>(), core::mem::size_of::<usize>());
    core::mem::transmute_copy::<usize, T>(&(base + rva))
}

unsafe fn read<T: Copy>(at: usize) -> T {
    (at as *const T).read_unaligned()
}

fn game_alloc(base: usize, size: u32) -> usize {
    // SAFETY: the game's allocator (size in ecx, 16-byte aligned), checked by `prologues_match`.
    unsafe { f::<unsafe extern "system" fn(u32) -> usize>(base, GAME_ALLOC)(size) }
}

fn prologues_match(base: usize) -> Option<usize> {
    PROLOGUES.iter().position(|(rva, bytes)| {
        // SAFETY: the supported image's code, mapped at `base`.
        let have = unsafe { core::slice::from_raw_parts((base + rva) as *const u8, bytes.len()) };
        have != bytes
    })
}

impl Meter {
    /// Shows the meter (`on`) with the picture `spec`, or hides it. Call from the per-frame step.
    pub fn update(&mut self, base: usize, now: u64, on: bool, spec: impl FnOnce(f32, f32) -> String, log: &mut dyn FnMut(&str)) {
        if base == 0 || self.stage == Stage::Failed || (!on && self.stage == Stage::Idle) {
            return;
        }
        match self.stage {
            Stage::Idle => {
                // SAFETY: checks first; the game's own functions as it calls them.
                match unsafe { self.load(base) } {
                    Ok(()) => {
                        // SAFETY: the view and reference just made.
                        let st = unsafe { self.state_line() };
                        let l = alloc::format!("METER movie loaded, view {:#x} at {}x{} ({st}): waiting for it to be ready", self.view, self.size.0, self.size.1);
                        log(&l);
                        self.stage = Stage::Waiting(now);
                    }
                    Err(e) => {
                        let l = alloc::format!("METER no meter on screen: {e}");
                        log(&l);
                        self.stage = Stage::Failed;
                    }
                }
                return;
            }
            Stage::Waiting(since) => {
                // SAFETY: the view we made (never freed).
                let ready = unsafe { self.root(base) }.is_some();
                if !ready {
                    if now.saturating_sub(since) > READY_MS {
                        // SAFETY: our view and reference (never freed); plain reads.
                        let l = unsafe { self.state_line() };
                        log(&alloc::format!("METER the view never got ready ({l}): no meter on screen"));
                        self.stage = Stage::Failed;
                    }
                    return;
                }
                // SAFETY: as above; a component of the game's own kind for our view.
                unsafe { self.make_component(base) };
                if self.comp == 0 {
                    log("METER no memory for the draw component: no meter on screen");
                    self.stage = Stage::Failed;
                    return;
                }
                // SAFETY: as above.
                let st = unsafe { self.state_line() };
                log(&alloc::format!("METER ready ({st})"));
                self.stage = Stage::Ready;
            }
            Stage::Ready | Stage::Failed => {}
        }
        if self.stage != Stage::Ready {
            return;
        }
        let want = if on { spec(self.size.0, self.size.1) } else { String::new() };
        if want != self.shown {
            // SAFETY: our view's root, under the scene manager's lock.
            match unsafe { self.draw(base, &want) } {
                Ok(path) => {
                    if self.path.is_none() {
                        let l = alloc::format!("METER drawing through {}", core::str::from_utf8(&PATHS[path][..PATHS[path].len() - 1]).unwrap_or("?"));
                        log(&l);
                    }
                    self.path = Some(path);
                    self.shown = want;
                }
                Err(e) => {
                    let l = alloc::format!("METER drawing failed ({e}): no meter on screen");
                    log(&l);
                    self.hide(base);
                    self.stage = Stage::Failed;
                    return;
                }
            }
        }
        // SAFETY: our component, registered at most once at a time.
        unsafe {
            if on && !self.registered {
                f::<unsafe extern "system" fn(usize, usize)>(base, DRAW_REGISTER)(self.comp, 0);
                self.registered = true;
            } else if !on {
                self.hide(base);
            }
        }
    }

    fn hide(&mut self, base: usize) {
        if self.registered {
            // SAFETY: our registered component.
            unsafe { f::<unsafe extern "system" fn(usize)>(base, DRAW_UNREGISTER)(self.comp) };
            self.registered = false;
        }
    }

    /// The UI canvas: the widest 16:9 view of the game's scenes (at least 1280 wide), else the
    /// first with a size, else 1920 x 1080.
    unsafe fn canvas(mgr: usize) -> (f32, f32) {
        let n = read::<u32>(mgr + 0x1C).min(256) as usize;
        let list = read::<usize>(mgr + 0x20);
        let mut first = None;
        let mut best: Option<(f32, f32)> = None;
        if list != 0 {
            for i in 0..n {
                let scene = read::<usize>(list + 8 * i);
                if scene < 0x10000 {
                    continue;
                }
                let view = read::<usize>(scene + 0x1328);
                if view < 0x10000 {
                    continue;
                }
                let (w, h) = (read::<f32>(view + 0xA0), read::<f32>(view + 0xA4));
                if !(w.is_finite() && h.is_finite() && w >= 64.0 && h >= 64.0 && w <= 16384.0 && h <= 16384.0) {
                    continue;
                }
                first.get_or_insert((w, h));
                if w >= 1280.0 && ((w / h) - 16.0 / 9.0).abs() < 0.04 && best.is_none_or(|b| w > b.0) {
                    best = Some((w, h));
                }
            }
        }
        best.or(first).unwrap_or((1920.0, 1080.0))
    }

    unsafe fn load(&mut self, base: usize) -> Result<(), String> {
        if let Some(i) = prologues_match(base) {
            return Err(alloc::format!("game function {:#x} is not as expected", PROLOGUES[i].0 + 0x1_4000_0000));
        }
        let store = base + STORE;
        if read::<usize>(store) != base + STORE_VTABLE {
            return Err(String::from("the movie store is not as expected"));
        }
        if read::<u32>(store + 0x58) == 0xFFFF_FFFE {
            return Err(String::from("the movie store is full"));
        }
        let mgr = read::<usize>(base + SCENE_MGR);
        if mgr < 0x10000 {
            return Err(String::from("no UI scene manager yet"));
        }
        let loader = read::<usize>(store + 0xB8);
        if loader < 0x10000 || read::<usize>(loader + 8) < 0x10000 {
            return Err(String::from("the movie store has no loader"));
        }
        self.size = Self::canvas(mgr);

        // The movie's definition, from our bytes (kept for the whole run: `MOVIE` is static).
        let url: &'static mut [u8; 256] = Box::leak(Box::new([0u8; 256]));
        f::<unsafe extern "system" fn(*mut u8, u32, *const u8, u32, u8, *const u8)>(base, MEMORY_URL)(
            url.as_mut_ptr(),
            256,
            MOVIE.as_ptr(),
            MOVIE.len() as u32,
            0,
            NAME.as_ptr(),
        );
        let def = f::<unsafe extern "system" fn(usize, u32, *const u8) -> usize>(base, CREATE_MOVIE)(read::<usize>(loader + 8), read::<u32>(loader + 0x18), url.as_ptr());
        if def == 0 {
            return Err(String::from("the game would not make a movie of our file"));
        }
        // A store slot under the movie's name, holding it.
        let hash = f::<unsafe extern "system" fn(u32, *const u8) -> u32>(base, HASH_NS)(1, NAME.as_ptr());
        let mut slot = u32::MAX;
        f::<unsafe extern "system" fn(usize, *mut u32, u32, usize) -> *mut u32>(base, ADD_SLOT)(store, &mut slot, hash, 0);
        let entry = f::<unsafe extern "system" fn(usize, u32) -> usize>(base, STORE_ENTRY)(store, slot);
        if slot == u32::MAX || entry == 0 {
            return Err(String::from("no store slot for the movie"));
        }
        f::<unsafe extern "system" fn(usize, usize)>(base, REF_ASSIGN)(entry + 8, def);

        // A view of it at the canvas's size.
        let index = read::<u32>(store + 8).wrapping_add(slot & 0x3F_FFFF) & 0x0FFF_FFFF;
        let reference: &'static mut [u32; 3] = Box::leak(Box::new([hash, 0x5000_0000 | index, VIEW_FLAGS]));
        self.reference = reference.as_ptr() as usize;
        self.slot = slot;
        let (w, h) = self.size;
        let mut params = ViewParams([0; 16]);
        params.0[4] = w.to_bits();
        params.0[5] = h.to_bits();
        params.0[6] = w.to_bits();
        params.0[7] = h.to_bits();
        params.0[8] = hash;
        params.0[9] = VIEW_FLAGS;
        params.0[11] = 1;
        params.0[12] = 1;
        let view = game_alloc(base, 0x1100);
        if view == 0 {
            return Err(String::from("no memory for the view"));
        }
        let pair: [usize; 2] = [reference.as_ptr() as usize, 0];
        f::<unsafe extern "system" fn(usize, *const usize, *const ViewParams) -> usize>(base, VIEW_CTOR)(view, pair.as_ptr(), &params);
        self.view = view;

        // Our own scene, which advances it.
        let mut id = SCENE_ID;
        let found = f::<unsafe extern "system" fn(usize, u32) -> usize>(base, SCENE_FIND)(mgr, id);
        let scene = if found != 0 && found != mgr + 168 {
            found
        } else {
            let scene = game_alloc(base, 4944);
            if scene == 0 {
                return Err(String::from("no memory for the scene"));
            }
            f::<unsafe extern "system" fn(usize, usize, *mut u32, u32) -> usize>(base, SCENE_CTOR)(scene, read::<usize>(mgr + 5112), &mut id, 2);
            (scene as *mut u32).byte_add(4900).write_unaligned(10);
            scene
        };
        f::<unsafe extern "system" fn(usize, usize)>(base, SCENE_SET_VIEW)(scene, view);
        if found == 0 || found == mgr + 168 {
            f::<unsafe extern "system" fn(usize, usize)>(base, SCENE_ADD)(mgr, scene);
        }
        Ok(())
    }

    unsafe fn make_component(&mut self, base: usize) {
        let comp = game_alloc(base, 208);
        if comp == 0 {
            return;
        }
        f::<unsafe extern "system" fn(usize) -> usize>(base, COMP_CTOR)(comp);
        let p = comp as *mut u8;
        p.add(120).cast::<usize>().write_unaligned(self.view);
        p.add(128).cast::<usize>().write_unaligned(0);
        p.add(200).cast::<u32>().write_unaligned(2);
        p.add(205).write(0);
        p.add(206).write(0);
        p.add(207).write(0);
        // Above the game's own movies (theirs stay below about 1 000 012).
        p.add(88).cast::<i32>().write_unaligned(0x4000_0000);
        self.comp = comp;
    }

    /// The view's movie root, once there is one of the expected kind.
    unsafe fn root(&self, base: usize) -> Option<usize> {
        let movie = read::<usize>(self.view + 0xC0);
        if movie < 0x10000 {
            return None;
        }
        let root = read::<usize>(movie + 0x18);
        (root >= 0x10000 && read::<usize>(root) == base + ROOT_VTABLE).then_some(root)
    }

    /// What the view and its reference hold, for the log.
    unsafe fn state_line(&self) -> String {
        let v = self.view;
        let r = self.reference as *const u32;
        let movie = read::<usize>(v + 0xC0);
        alloc::format!(
            "slot {:#x}, ref [{:#x} {:#x} {:#x}], view +b0 {:#x} +b8 {:#x} +c0 {:#x} +c8 {:#x} +cc {:#x} +d0 {:#x} +d4 {:#x}, movie +18 {:#x}",
            self.slot,
            r.read(),
            r.add(1).read(),
            r.add(2).read(),
            read::<usize>(v + 0xB0),
            read::<usize>(v + 0xB8),
            movie,
            read::<u32>(v + 0xC8),
            read::<u32>(v + 0xCC),
            read::<u32>(v + 0xD0),
            read::<u32>(v + 0xD4),
            if movie >= 0x10000 { read::<usize>(movie + 0x18) } else { 0 },
        )
    }

    /// Calls the movie's `tk_draw(spec)`; the path that worked.
    unsafe fn draw(&mut self, base: usize, spec: &str) -> Result<usize, &'static str> {
        let Some(root) = self.root(base) else { return Err("the view has no movie root") };
        let mgr = read::<usize>(base + SCENE_MGR);
        if mgr < 0x10000 {
            return Err("no UI scene manager");
        }
        let mut text: Vec<u8> = Vec::with_capacity(spec.len() + 1);
        text.extend_from_slice(spec.as_bytes());
        text.push(0);
        let mut arg = Value::undefined();
        arg.kind = 6;
        arg.data = text.as_ptr() as u64;
        let invoke = read::<usize>(read::<usize>(root) + 0x1C8);
        if invoke != base + INVOKE {
            return Err("the root's invoke is not as expected");
        }
        let invoke: unsafe extern "system" fn(usize, *const u8, *mut Value, *const Value, u32) -> u8 = core::mem::transmute(invoke);
        let lock = mgr + 0x1420;
        f::<unsafe extern "system" fn(usize)>(base, LOCK_ENTER)(lock);
        let order: Vec<usize> = match self.path {
            Some(p) => alloc::vec![p],
            None => (0..PATHS.len()).collect(),
        };
        let mut done = None;
        for i in order {
            let mut out = Value::undefined();
            let ok = invoke(root, PATHS[i].as_ptr(), &mut out, &arg, 1) != 0;
            if out.kind & 0x40 != 0 {
                f::<unsafe extern "system" fn(*mut Value, u64)>(base, VALUE_RELEASE)(&mut out, out.data);
            }
            if ok {
                done = Some(i);
                break;
            }
        }
        f::<unsafe extern "system" fn(usize)>(base, LOCK_LEAVE)(lock);
        done.ok_or("the movie has no tk_draw it would run")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_movie_is_ours() {
        assert_eq!(&MOVIE[..3], b"GFX");
        assert_eq!(u32::from_le_bytes([MOVIE[4], MOVIE[5], MOVIE[6], MOVIE[7]]) as usize, MOVIE.len());
        let has = |s: &[u8]| MOVIE.windows(s.len()).any(|w| w == s);
        assert!(has(b"tk_draw") && has(b"Meter") && has(b"truekeys"));
    }

    #[test]
    fn value_is_48_bytes() {
        assert_eq!(core::mem::size_of::<Value>(), 48);
        assert_eq!(core::mem::align_of::<ViewParams>(), 16);
    }
}
