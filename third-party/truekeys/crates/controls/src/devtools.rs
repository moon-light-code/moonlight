//! Debug tools on two keys (research tools first written by Night6767), files next to the game:
//!
//! - **F11**: `truekeys-dump-<n>.txt`, read only: what the plug-in sees now (state, keys, layers),
//!   every mapping of the game's controls grouped by its input context (active contexts first),
//!   the camera's look block, and the weapon slots / inventory. In a menu also the menus' focus
//!   trees (`truekeys-menu-tree-<n>.txt`, menu.rs). And a scan of the process memory for
//!   `INPUT_` names on a thread of its own (`truekeys-names-<n>.txt`): names matched against the
//!   game's controls, for actions data/actions.tsv has no name for.
//! - **F8**: starts / stops a recording, `truekeys-timeline-<n>.txt`: per frame where something
//!   changed, the held keys, the actions the plug-in drives and their values, the mouse; which
//!   input contexts are active whenever that changes; the player's equipped-weapons component
//!   (ECS 0x19) byte changes; with `write_watch = on` ([options]) also each code address that wrote
//!   the equipped weapon (hardware watchpoints, watch.rs), reported when the recording stops.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use host::sys::{self, File, WidePath};

use crate::peek::{copy, obj, ptr, r32, r64, r8, rel};

/// The game's control system (the mapper): controls (`+0x44` count, `+0x48` array, 0x160 each,
/// `+0x128` name hash, `+0x04 / +0x08` its mappings) and the per-source records (`+0x2F0`).
const MAPPER: usize = 0x0AB7_7B90;
const CONTROLS: usize = 0x0AB7_7BD4;
const CONTROL_SIZE: usize = 0x160;
const SOURCES: usize = 0x0AB7_7E80;
/// Mapping classes (vtable RVAs).
const PLAIN: usize = 0x065B_4C80;
const STEPS: usize = 0x065B_4E00;
const THRESHOLD: usize = 0x065B_4F20;

pub struct Dev {
    f11: bool,
    f8: bool,
    dumps: u32,
    rec: Option<Rec>,
    pub write_watch: bool,
}

struct Rec {
    file: File,
    n: u32,
    t0: u64,
    last: String,
    ctx_sig: u64,
    ctx_at: u64,
    comp19: usize,
    comp19_was: Vec<u8>,
    lines: u32,
}

/// What the step hands the recorder each frame.
pub struct Frame<'a> {
    pub state: &'a str,
    pub layer: &'a str,
    pub held: &'a [u16],
    pub values: &'a BTreeMap<usize, f32>,
    pub mouse: (i32, i32),
    pub name: &'a dyn Fn(usize) -> String,
}

static NAMES_RUNNING: AtomicBool = AtomicBool::new(false);
static NAMES_N: AtomicU32 = AtomicU32::new(0);

impl Dev {
    pub const fn new() -> Self {
        Dev { f11: false, f8: false, dumps: 0, rec: None, write_watch: false }
    }

    /// Whether F11 / F8 changed since the last call to [`Dev::keys`].
    pub fn wants(&self, f11: bool, f8: bool) -> bool {
        f11 != self.f11 || f8 != self.f8
    }

    /// F11 / F8 presses (with the game's window in front). Returns log lines.
    pub fn keys(&mut self, base: usize, f11: bool, f8: bool, header: &str, hashes: &[u32], name_of: &dyn Fn(u32) -> String, extra: &mut dyn FnMut(&mut Vec<String>)) -> Vec<String> {
        let mut log = Vec::new();
        if f11 && !self.f11 {
            self.dumps += 1;
            let n = self.dumps;
            let mut out = alloc::vec![String::from(header)];
            atlas(base, name_of, &mut out);
            camera_block(base, &mut out);
            extra(&mut out);
            let ok = write(&alloc::format!("truekeys-dump-{n}.txt"), &out);
            crate::menu::ask_dump();
            let scan = names_start(base, hashes);
            log.push(alloc::format!(
                "F11 dump {n}: truekeys-dump-{n}.txt ({}); menu trees asked; name scan {}",
                if ok { "written" } else { "FAILED" },
                if scan { "started (truekeys-names-*.txt when done)" } else { "already running" }
            ));
        }
        if f8 && !self.f8 {
            match self.rec.take() {
                Some(mut r) => {
                    let mut tail = String::new();
                    if self.write_watch {
                        let threads = host::watch::arm(false);
                        let hits = host::watch::HITS.load(Ordering::Relaxed);
                        let _ = write!(tail, "write watch off ({threads} threads); {hits} write(s) to the equipped weapon, last 64 by code address:\n");
                        let mut by: BTreeMap<usize, u32> = BTreeMap::new();
                        for s in &host::watch::RING[..(hits as usize).min(64)] {
                            *by.entry(s.load(Ordering::Relaxed)).or_default() += 1;
                        }
                        for (rip, n) in by {
                            let _ = writeln!(tail, "  {} x{n} (slot {})", rel(base, rip & !1), rip & 1);
                        }
                    }
                    let _ = writeln!(tail, "recording stopped after {} ms, {} lines", sys::now_ms().saturating_sub(r.t0), r.lines);
                    r.file.write(tail.as_bytes());
                    r.file.flush();
                    log.push(alloc::format!("F8 recording {} stopped (truekeys-timeline-{}.txt)", r.n, r.n));
                }
                None => {
                    static N: AtomicU32 = AtomicU32::new(0);
                    let n = N.fetch_add(1, Ordering::Relaxed) + 1;
                    let path = WidePath::join(&[&sys::exe_dir()], &alloc::format!("truekeys-timeline-{n}.txt"));
                    match File::create(&path) {
                        Some(mut file) => {
                            let comp19 = crate::weapons::component(base, 0x19).unwrap_or(0);
                            let mut head = alloc::format!("{header}\nrecording {n}: ms state layer | keys | actions | mouse\n");
                            if self.write_watch && comp19 != 0 {
                                host::watch::TARGETS[0].store(comp19 + 0x88, Ordering::Relaxed);
                                host::watch::TARGETS[1].store(comp19 + 0x90, Ordering::Relaxed);
                                host::watch::HITS.store(0, Ordering::Relaxed);
                                let threads = host::watch::arm(true);
                                let _ = writeln!(head, "write watch on the equipped weapon ({:#x} +0x88 / +0x90) in {threads} threads", comp19);
                            }
                            file.write(head.as_bytes());
                            let comp19_was = if comp19 != 0 { copy(comp19, 0x1D0).unwrap_or_default() } else { Vec::new() };
                            self.rec = Some(Rec { file, n, t0: sys::now_ms(), last: String::new(), ctx_sig: 0, ctx_at: 0, comp19, comp19_was, lines: 0 });
                            log.push(alloc::format!("F8 recording {n} started (truekeys-timeline-{n}.txt; F8 again stops it)"));
                        }
                        None => log.push(String::from("F8 recording: could not create the file")),
                    }
                }
            }
        }
        self.f11 = f11;
        self.f8 = f8;
        log
    }

    /// One frame of the recording.
    pub fn frame(&mut self, base: usize, f: &Frame, name_of: &dyn Fn(u32) -> String) {
        let Some(r) = self.rec.as_mut() else { return };
        let now = sys::now_ms();
        let t = now.saturating_sub(r.t0);
        let mut line = alloc::format!("{} {} |", f.state, f.layer);
        for &k in f.held {
            let _ = write!(line, " {}", crate::config::key_name(k));
        }
        line.push_str(" |");
        for (&id, &v) in f.values {
            if v != 0.0 {
                let _ = write!(line, " {}={v:.2}", (f.name)(id));
            }
        }
        let moved = f.mouse != (0, 0);
        if moved {
            let _ = write!(line, " | mouse {:+},{:+}", f.mouse.0, f.mouse.1);
        }
        let mut out = String::new();
        if line != r.last || moved {
            let _ = writeln!(out, "{:>7} {line}", t);
            r.last = line;
        }
        // Active contexts, every ~250 ms: the list when it changes.
        if now >= r.ctx_at + 250 {
            r.ctx_at = now;
            let ctxs = active_contexts(base, name_of);
            let sig = ctxs.iter().fold(0u64, |a, (o, _)| a.rotate_left(9) ^ *o as u64);
            if sig != r.ctx_sig {
                r.ctx_sig = sig;
                let _ = writeln!(out, "{:>7} CONTEXTS {}", t, ctxs.iter().map(|(o, s)| alloc::format!("{o:#x}[{s}]")).collect::<Vec<_>>().join(" "));
            }
        }
        // The equipped-weapons component: bytes that changed.
        if r.comp19 != 0 {
            if let Some(now_b) = copy(r.comp19, 0x1D0) {
                if now_b.len() == r.comp19_was.len() && now_b != r.comp19_was {
                    let mut l = alloc::format!("{:>7} EQUIPPED", t);
                    let mut i = 0;
                    while i < now_b.len() {
                        if now_b[i..i + 8] != r.comp19_was[i..i + 8] {
                            let (a, b) = (u64::from_le_bytes(r.comp19_was[i..i + 8].try_into().unwrap_or([0; 8])), u64::from_le_bytes(now_b[i..i + 8].try_into().unwrap_or([0; 8])));
                            let _ = write!(l, " +{i:#x} {a:#x}->{b:#x}");
                        }
                        i += 8;
                    }
                    let _ = writeln!(out, "{l}");
                }
                r.comp19_was = now_b;
            }
        }
        if !out.is_empty() {
            r.lines += out.lines().count() as u32;
            r.file.write(out.as_bytes());
        }
        if r.lines % 64 == 0 {
            r.file.flush();
        }
    }
}

fn write(name: &str, lines: &[String]) -> bool {
    let mut text = lines.join("\n");
    text.push('\n');
    sys::write_file_atomic(&WidePath::join(&[&sys::exe_dir()], name), text.as_bytes())
}

/// The game's controls: (count, array).
fn controls(base: usize) -> Option<(usize, usize)> {
    let count = r32(base + CONTROLS) as usize;
    let at = r64(base + CONTROLS + 4);
    (count > 0 && count < 100_000 && ptr(at)).then_some((count, at))
}

/// Every mapping: the controls' own lists and every source record's two lists.
fn mappings(base: usize) -> Vec<usize> {
    let mut out = Vec::new();
    if let Some((count, at)) = controls(base) {
        for i in 0..count {
            let c = at + i * CONTROL_SIZE;
            let (n, list) = (r32(c + 4) as usize, r64(c + 8));
            if n > 0 && n <= 16 && ptr(list) {
                out.extend((0..n).map(|k| r64(list + 8 * k)));
            }
        }
    }
    let groups = r32(base + SOURCES) as usize & 0x0FFF_FFFF;
    let g = r64(base + SOURCES + 8);
    if groups > 0 && groups < 4096 && ptr(g) {
        if let Some(m) = copy(g, groups * 0x790) {
            let rd32 = |o: usize| u32::from_le_bytes(m[o..o + 4].try_into().unwrap_or([0; 4]));
            let rd64 = |o: usize| u64::from_le_bytes(m[o..o + 8].try_into().unwrap_or([0; 8])) as usize;
            for k in 0..groups {
                let blk = k * 0x790;
                for j in 0..16 {
                    if m[blk + j] >= 0x80 {
                        continue;
                    }
                    let r = blk + 0x10 + j * 0x78;
                    for (n, p) in [(rd32(r + 0xC) as usize, rd64(r + 0x10)), (rd32(r + 0x1C) as usize, rd64(r + 0x20))] {
                        if n > 0 && n <= 256 && ptr(p) {
                            if let Some(l) = copy(p, n * 8) {
                                out.extend((0..n).map(|q| u64::from_le_bytes(l[q * 8..q * 8 + 8].try_into().unwrap_or([0; 8])) as usize));
                            }
                        }
                    }
                }
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out.retain(|&m| ptr(m));
    out
}

fn source_name(s: u32) -> String {
    match s {
        0xF000 => String::from("-"),
        0..=0xFF => crate::config::key_name(s as u16),
        0x1000..=0x10FF => alloc::format!("kbm:{:#x}", s & 0xFF),
        0x3000..=0x30FF => alloc::format!("pad:{:#x}", s & 0xFF),
        _ => alloc::format!("{s:#x}"),
    }
}

/// One mapping: (owner context, active, line).
fn mapping_line(base: usize, ctl: Option<(usize, usize)>, m: usize, name_of: &dyn Fn(u32) -> String) -> Option<(usize, bool, String)> {
    let mb = copy(m, 0x48)?;
    let rd64 = |o: usize| u64::from_le_bytes(mb[o..o + 8].try_into().unwrap_or([0; 8])) as usize;
    let index = usize::from(u16::from_le_bytes([mb[0x18], mb[0x19]]));
    let hash = ctl.filter(|&(n, _)| index < n).map_or(0, |(_, at)| r32(at + index * CONTROL_SIZE + 0x128));
    let kind = match rd64(0).wrapping_sub(base) {
        PLAIN => "plain",
        STEPS => "steps",
        THRESHOLD => "thresh",
        _ => "other",
    };
    let set = rd64(0x10);
    let (n, entries) = (r32(set + 4) as usize, r64(set + 8));
    let mut ents = String::new();
    if n > 0 && n <= 32 && ptr(entries) {
        for j in 0..n {
            let e = entries + 12 * j;
            let (a, b, mode) = (r32(e), r32(e + 4), r32(e + 8) & 0xFF);
            let _ = write!(ents, "{}{}{} m{mode}", if j > 0 { ", " } else { "" }, source_name(a), if b == 0xF000 { String::new() } else { alloc::format!("+{}", source_name(b)) });
        }
    }
    let active = mb[0x41] == 1;
    let state = u32::from_le_bytes(mb[0x1C..0x20].try_into().unwrap_or([0; 4]));
    Some((rd64(8), active, alloc::format!("{:<36} ctl {index:#05x} {kind:<6} {} st {state} : {ents}", name_of(hash), if active { "ACTIVE" } else { "off   " })))
}

fn atlas(base: usize, name_of: &dyn Fn(u32) -> String, out: &mut Vec<String>) {
    let ctl = controls(base);
    let mut groups: BTreeMap<usize, Vec<(bool, String)>> = BTreeMap::new();
    for m in mappings(base) {
        if let Some((owner, active, line)) = mapping_line(base, ctl, m, name_of) {
            groups.entry(owner).or_default().push((active, line));
        }
    }
    let mut order: Vec<(usize, usize, usize)> = groups.iter().map(|(o, v)| (*o, v.iter().filter(|x| x.0).count(), v.len())).collect();
    order.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    out.push(alloc::format!("\n== MAPPINGS by input context ({} contexts; mapper at game+{MAPPER:#x})", order.len()));
    for (owner, act, total) in order {
        let extra = if ptr(owner) { alloc::format!("vt {} type {:#x} prio {:#x}/{:#x}", rel(base, r64(owner)), r32(owner + 0x10), r32(owner + 0x130), r32(owner + 0x134)) } else { String::new() };
        out.push(alloc::format!("\n-- context {owner:#x} {extra}: {act} active of {total}"));
        let mut lines = groups.remove(&owner).unwrap_or_default();
        lines.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        out.extend(lines.into_iter().map(|(_, l)| alloc::format!("   {l}")));
    }
}

/// The input contexts with an active mapping, with a few of their action names.
fn active_contexts(base: usize, name_of: &dyn Fn(u32) -> String) -> Vec<(usize, String)> {
    let ctl = controls(base);
    let mut by: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    let Some((n, at)) = ctl else { return Vec::new() };
    for i in 0..n {
        let c = at + i * CONTROL_SIZE;
        let (k, list) = (r32(c + 4) as usize, r64(c + 8));
        if k == 0 || k > 16 || !ptr(list) {
            continue;
        }
        for j in 0..k {
            let m = r64(list + 8 * j);
            if ptr(m) && r8(m + 0x41) == 1 {
                let v = by.entry(r64(m + 8)).or_default();
                if v.len() < 2 {
                    v.push(name_of(r32(c + 0x128)));
                }
            }
        }
    }
    by.into_iter().map(|(o, v)| (o, v.join(","))).collect()
}

fn camera_block(base: usize, out: &mut Vec<String>) {
    let block = crate::camera::LAST_BLOCK.load(Ordering::Relaxed);
    out.push(alloc::format!("\n== CAMERA look block {block:#x} (last filled by the look function; 0x700 bytes)"));
    if !ptr(block) {
        out.push(String::from("  none yet (move the mouse in play first)"));
        return;
    }
    crate::peek::rows(out, block, 0x700, "  ");
    for off in [0xA0usize, 0x140, 0x1C0, 0x240, 0x2C0, 0x340, 0x3D0, 0x450, 0x4D0, 0x550, 0x5F0, 0x670] {
        let node = block + off;
        let core = r64(node + 0x38);
        out.push(alloc::format!("  node +{off:#x}: vt {} inputs {} core {core:#x}{}", rel(base, r64(node)), r32(node + 0xC), if obj(base, core) { alloc::format!(" (vt {})", rel(base, r64(core))) } else { String::new() }));
    }
}

// --- INPUT_ name scan (F11), on a thread of its own ---------------------------------------------

struct ScanArgs {
    hashes: Vec<u32>,
    mapped: Vec<bool>,
    n: u32,
}

fn names_start(base: usize, hashes: &[u32]) -> bool {
    if NAMES_RUNNING.swap(true, Ordering::AcqRel) {
        return false;
    }
    // Which of the plug-in's actions (by hash) have a mapping in the game's controls.
    let mut mapped_hashes: Vec<u32> = Vec::new();
    if let Some((n, at)) = controls(base) {
        for i in 0..n {
            let c = at + i * CONTROL_SIZE;
            if r32(c + 4) != 0 {
                mapped_hashes.push(r32(c + 0x128));
            }
        }
    }
    let mapped = hashes.iter().map(|h| mapped_hashes.contains(h)).collect();
    let n = NAMES_N.fetch_add(1, Ordering::Relaxed) + 1;
    let args = alloc::boxed::Box::new(ScanArgs { hashes: hashes.to_vec(), mapped, n });
    let p = alloc::boxed::Box::into_raw(args) as usize;
    if !host::watch::spawn(names_thread, p) {
        // SAFETY: the box made above, not handed to a thread.
        drop(unsafe { alloc::boxed::Box::from_raw(p as *mut ScanArgs) });
        NAMES_RUNNING.store(false, Ordering::Release);
        return false;
    }
    true
}

unsafe extern "system" fn names_thread(p: usize) -> u32 {
    let args = alloc::boxed::Box::from_raw(p as *mut ScanArgs);
    names_scan(&args);
    NAMES_RUNNING.store(false, Ordering::Release);
    0
}

fn names_scan(a: &ScanArgs) {
    let t0 = sys::now_ms();
    let mut found: BTreeMap<String, u32> = BTreeMap::new();
    let name_char = |b: u8| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_';
    let mut scanned = 0usize;
    let mut at = 0x1_0000usize;
    const PIECE: usize = 4 << 20;
    while at < 0x7FFF_FFFF_0000 {
        let Some(r) = sys::query(at) else { break };
        let next = r.base.saturating_add(r.size).max(at + 0x1000);
        if r.readable() && (r.kind == 0x2_0000 || r.kind == 0x100_0000) && r.protect & 0x300 == 0 {
            let mut off = 0;
            while off < r.size {
                let len = PIECE.min(r.size - off);
                if let Some(buf) = copy(r.base + off, len) {
                    scanned += len;
                    let mut i = 0;
                    while i + 6 <= buf.len() {
                        let Some(p) = buf[i..].windows(6).position(|w| w == b"INPUT_") else { break };
                        let s = i + p;
                        let mut e = s + 6;
                        while e < buf.len() && name_char(buf[e]) {
                            e += 1;
                        }
                        if e - s > 8 && e - s < 80 {
                            *found.entry(String::from_utf8_lossy(&buf[s..e]).into_owned()).or_default() += 1;
                        }
                        i = s + 6;
                    }
                    const W: &[u8] = b"I\0N\0P\0U\0T\0_\0";
                    let mut i = 0;
                    while i + W.len() <= buf.len() {
                        let Some(p) = buf[i..].windows(W.len()).position(|w| w == W) else { break };
                        let s = i + p;
                        let mut e = s + W.len();
                        while e + 1 < buf.len() && buf[e + 1] == 0 && name_char(buf[e]) {
                            e += 2;
                        }
                        if (e - s) / 2 > 8 && (e - s) / 2 < 80 {
                            *found.entry(buf[s..e].iter().step_by(2).map(|&b| b as char).collect()).or_default() += 1;
                        }
                        i = s + W.len();
                    }
                }
                off += if len > 256 && off + len < r.size { len - 256 } else { len };
            }
        }
        at = next;
    }
    let mut out = alloc::vec![alloc::format!(
        "INPUT_ name scan {}: {} MB in {} ms, {} names",
        a.n,
        scanned >> 20,
        sys::now_ms().saturating_sub(t0),
        found.len()
    )];
    out.push(String::from("\n== names of the game's actions (id  name  hash  mapped  seen)"));
    let mut named = alloc::vec![false; a.hashes.len()];
    let mut other = Vec::new();
    for (name, count) in &found {
        let h = host::hash::joaat(name);
        match a.hashes.iter().position(|&x| x == h) {
            Some(id) => {
                named[id] = true;
                out.push(alloc::format!("{id:#05x}  {name:<48} {h:#010x}  {}  x{count}", if a.mapped[id] { "mapped" } else { "no mapping (PC-only?)" }));
            }
            None => other.push(alloc::format!("{name:<48} {h:#010x}  x{count}")),
        }
    }
    out.push(alloc::format!("\n== names that are no action of the table ({})", other.len()));
    out.extend(other);
    out.push(String::from("\n== actions still without a name (id  hash  mapped)"));
    for (id, &h) in a.hashes.iter().enumerate() {
        if !named[id] {
            out.push(alloc::format!("{id:#05x}  {h:#010x}  {}", if a.mapped[id] { "mapped" } else { "-" }));
        }
    }
    write(&alloc::format!("truekeys-names-{}.txt", a.n), &out);
}
