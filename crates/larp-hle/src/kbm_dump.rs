//! Diagnostic: writes the title's whole control/mapping table and the active
//! mappings as they change to `kbm-controls.log` beside `vodka.exe`, so every
//! `INPUT_*` action and the pad sources it reads in each context can be
//! moved to native keyboard sources. Read-only; runs under the control
//! system's lock from `native_actions::input_update`.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::{Mutex, OnceLock};

const CONTROL_SIZE: usize = 0x160;
/// Diagnostic logs only with `LARP_KBM_DIAG=1`.
pub fn diag_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LARP_KBM_DIAG").is_some_and(|v| v == "1"))
}

const LOG_FILE: &str = "kbm-controls.log";
const MAX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Default)]
struct DumpState {
    started: bool,
    controls_len: usize,
    /// Mapping pointer -> (control index, set pointer) already described.
    seen: HashMap<u64, (u16, u64)>,
    /// Active `(source key, control hash)` pairs at the last scan.
    active: HashSet<(u32, u32)>,
    last_ctx: String,
    /// Raw words of the stick / mouse-axis source records, as last logged.
    records: HashMap<u32, String>,
    record_lines: u32,
}

fn state() -> std::sync::MutexGuard<'static, DumpState> {
    static S: OnceLock<Mutex<DumpState>> = OnceLock::new();
    S.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

fn ptr_ok(at: u64) -> bool {
    (0x1_0000..0x7fff_ffff_0000).contains(&at)
}

unsafe fn rd32(at: u64) -> u32 {
    unsafe { (at as *const u32).read_unaligned() }
}
unsafe fn rd64(at: u64) -> u64 {
    unsafe { (at as *const u64).read_unaligned() }
}

fn class_name(vt: u64) -> String {
    match vt {
        0x065b_4c80 => "plain".into(),
        0x065b_4e00 => "steps".into(),
        0x065b_4f20 => "threshold".into(),
        other => format!("vt{other:#x}"),
    }
}

/// One mapping described: class, active flag and its source entries.
unsafe fn describe(base: u64, m: u64, hash: u32, ctl: u16) -> String {
    let vt = unsafe { rd64(m) }.wrapping_sub(base);
    let active = unsafe { ((m + 0x41) as *const u8).read() };
    let set = unsafe { rd64(m + 0x10) };
    let mut s = format!("map {m:#x} ctl={ctl} hash={hash:#010x} class={} active={active}", class_name(vt));
    // Layout probe: the mapping's words 0x20..0x60 and the first words behind
    // the pointers at 0x30 and 0x50 (results, states).
    {
        let words: Vec<String> = (0x20..0x60u64).step_by(4).map(|o| format!("{:08x}", unsafe { rd32(m + o) })).collect();
        let _ = write!(s, " raw20=[{}]", words.join(" "));
        for off in [0x30u64, 0x50] {
            let p = unsafe { rd64(m + off) };
            if ptr_ok(p) {
                let w: Vec<String> = (0..16u64).map(|i| format!("{:08x}", unsafe { rd32(p + i * 4) })).collect();
                let _ = write!(s, " at{off:x}=[{}]", w.join(" "));
            }
        }
    }
    if ptr_ok(set) {
        let cnt = unsafe { rd32(set + 4) } as usize;
        let eptr = unsafe { rd64(set + 8) };
        if cnt <= 32 && ptr_ok(eptr) {
            s.push_str(" src=[");
            for j in 0..cnt {
                let at = eptr + (j * 12) as u64;
                let (a, b, c) = unsafe { (rd32(at), rd32(at + 4), rd32(at + 8)) };
                let _ = write!(s, "{}{a:#x}/{b:#x}/{c:#x}", if j > 0 { " " } else { "" });
            }
            s.push(']');
        }
    }
    s
}

/// Scans and returns the text to append to the log (written after unlock).
/// SAFETY: call under `SYSTEM_LOCK` with the verified image `base`.
pub(crate) unsafe fn scan(base: u64, controls_count_rva: usize, sources_cap_rva: usize, ctx: String) -> Option<String> {
    let hdr = base + controls_count_rva as u64;
    let count = unsafe { rd32(hdr) } as usize;
    let cptr = unsafe { rd64(hdr + 4) };
    if count == 0 || count >= 100_000 || !ptr_ok(cptr) {
        return None;
    }
    let hash = |i: usize| unsafe { rd32(cptr + (i * CONTROL_SIZE) as u64 + 0x128) };
    let mut st = state();
    let mut out = String::new();
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());

    if !st.started || st.controls_len != count {
        st.started = true;
        st.controls_len = count;
        let _ = writeln!(out, "{secs} === controls {count}");
        for i in 0..count {
            let obj = cptr + (i * CONTROL_SIZE) as u64;
            let n = unsafe { rd32(obj + 4) } as usize;
            let mptr = unsafe { rd64(obj + 8) };
            let _ = writeln!(out, "control {i} {:#010x} maps={n}", hash(i));
            if n == 0 || n > 64 || !ptr_ok(mptr) {
                continue;
            }
            for k in 0..n {
                let m = unsafe { rd64(mptr + (k * 8) as u64) };
                if ptr_ok(m) {
                    let set = unsafe { rd64(m + 0x10) };
                    st.seen.insert(m, (i as u16, set));
                    let _ = writeln!(out, "  {}", unsafe { describe(base, m, hash(i), i as u16) });
                }
            }
        }
    }

    // Walk the source map: every source key, both lists, every mapping.
    let shdr = base + sources_cap_rva as u64;
    let groups = (unsafe { rd32(shdr) } & 0x0fff_ffff) as usize;
    let gptr = unsafe { rd64(shdr + 8) };
    if groups == 0 || groups >= 4096 || !ptr_ok(gptr) {
        return (!out.is_empty()).then_some(out);
    }
    let mut active: HashSet<(u32, u32)> = HashSet::new();
    let mut fresh: Vec<String> = Vec::new();
    let mut keys: Vec<u32> = Vec::new();
    for g in 0..groups {
        let blk = gptr + (g * 0x790) as u64;
        for j in 0..16u64 {
            let ctrl = unsafe { ((blk + j) as *const u8).read() };
            if ctrl >= 0x80 {
                continue;
            }
            let rec = blk + 0x10 + j * 0x78;
            let key = unsafe { rd32(rec) };
            keys.push(key);
            if matches!(key, 0x3012 | 0x3013 | 0x2210..=0x2213) {
                let words: Vec<String> = (0..0x78u64 / 4)
                    .map(|w| format!("{:08x}", unsafe { rd32(rec + w * 4) }))
                    .collect();
                let line = words.join(" ");
                if st.records.get(&key) != Some(&line) && st.record_lines < 4000 {
                    st.record_lines += 1;
                    let _ = writeln!(out, "{secs} rec {key:#x}: {line}");
                    st.records.insert(key, line);
                }
            }
            for (cnt_off, ptr_off) in [(0x0cu64, 0x10u64), (0x1cu64, 0x20u64)] {
                let n = unsafe { rd32(rec + cnt_off) } as usize;
                let p = unsafe { rd64(rec + ptr_off) };
                if n == 0 || n > 512 || !ptr_ok(p) {
                    continue;
                }
                for q in 0..n {
                    let m = unsafe { rd64(p + (q * 8) as u64) };
                    if !ptr_ok(m) {
                        continue;
                    }
                    let ctl = unsafe { ((m + 0x18) as *const u16).read_unaligned() };
                    if usize::from(ctl) >= count {
                        continue;
                    }
                    let h = hash(usize::from(ctl));
                    let set = unsafe { rd64(m + 0x10) };
                    if st.seen.get(&m) != Some(&(ctl, set)) {
                        st.seen.insert(m, (ctl, set));
                        fresh.push(format!("  key={key:#x} {}", unsafe { describe(base, m, h, ctl) }));
                    }
                    if unsafe { ((m + 0x41) as *const u8).read() } == 1 {
                        active.insert((key, h));
                    }
                }
            }
        }
    }
    if !fresh.is_empty() {
        keys.sort_unstable();
        let _ = writeln!(out, "{secs} === new mappings {} (source keys: {})", fresh.len(), keys.iter().map(|k| format!("{k:#x}")).collect::<Vec<_>>().join(" "));
        for f in fresh {
            out.push_str(&f);
            out.push('\n');
        }
    }
    if active != st.active || ctx != st.last_ctx {
        let mut on: Vec<_> = active.difference(&st.active).copied().collect();
        let mut off: Vec<_> = st.active.difference(&active).copied().collect();
        on.sort_unstable();
        off.sort_unstable();
        let fmt = |v: &[(u32, u32)]| v.iter().map(|(k, h)| format!("{k:#x}:{h:#010x}")).collect::<Vec<_>>().join(" ");
        let _ = writeln!(out, "{secs} ctx={ctx} active={} on: {} | off: {}", active.len(), fmt(&on), fmt(&off));
        st.active = active;
        st.last_ctx = ctx;
    }
    (!out.is_empty()).then_some(out)
}

/// Appends `text` to the log beside the exe (capped at 64 MiB).
pub(crate) fn write(text: &str) {
    let Some(path) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join(LOG_FILE))) else {
        return;
    };
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES) {
        return;
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        use std::io::Write;
        let _ = f.write_all(text.as_bytes());
    }
}
