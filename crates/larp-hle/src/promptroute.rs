//! The prompts on screen for the key table's routes by prompt
//! (`crate::keymap`, column 16 `KEY:MARKER`): build 1.0.2.1 only (the code
//! bytes of each function are compared first; another build gets no hook
//! and a warning). Placed only when the key table has such a route
//! (`crate::keymap::prompt_routes_wanted`, with `LARP_NATIVE_KEYMAP=1`) or
//! Esc follows the prompts (`crate::keymap::esc_by_prompt_wanted`: each
//! action's hash also goes to `crate::keymap::note_esc_back`); otherwise
//! nothing here runs. No log line per prompt.
//!
//! Read from the 1.0.2.1 binary (RVAs from the preferred base `0x140000000`):
//! - A prompt keeps actions, not buttons: pairs `{u16 id, u8 user, u8}` at
//!   `prompt + 0x6c` (count `+0x84`). The text builders `0xbb75b0(prompt, ..)`
//!   (footers, interaction options, world prompts; three strings at
//!   `+0x38`/`+0x48`/`+0x58`, kept inline when the string's last byte has
//!   its high bit set), `0x47e480(world, prompt, ..)` (the prompts drawn in
//!   the world, often without a `0xbb75b0` of their own) and
//!   `0xb1ea80(widget, prompt, ..)` call `0xbb77e0([0xab77bd8], [0xab7a315],
//!   &out, id, user)` for each pair, which writes the action's hash (the u32
//!   at `+0x128` of the action record) into `out`.
//!
//! What it does: detours on the three builders note, per thread, the prompt
//! being built; a detour on `0xbb77e0` runs the title's function, then, for
//! an action the key table watches (`crate::keymap::prompt_watched`), hands
//! the first text of the prompt being built to `crate::keymap::note_prompt`
//! (the prompt is on screen when its text has the rule's marker). A key
//! routed by prompt then goes to that action while the title keeps
//! rebuilding the prompt (`LARP_PROMPT_ROUTE_MS`, default 250 ms).

use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

const PREFERRED: usize = 0x1_4000_0000;

/// The prompt text builder (`rcx` = prompt), detoured (notes the prompt).
const PROMPT_TEXT: usize = 0x00bb_75b0;
/// `push r15; push r14; push r13`.
const PROMPT_TEXT_PROLOGUE: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55];
const PROMPT_TEXT_CODE: [u8; 0x20] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec, 0x88,
    0x00, 0x00, 0x00, 0x8a, 0x41, 0x30, 0x49, 0x89, 0xd6, 0x4c, 0x8d, 0x3d, 0xeb, 0x5b, 0xbd, 0x05,
];
/// The world prompt filler (`rcx` = the world prompt, `rdx` = the prompt it
/// fills), detoured to note `rdx`.
const WORLD_PROMPT: usize = 0x0047_e480;
const WORLD_PROMPT_CODE: [u8; 0x20] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x38,
    0x31, 0xc0, 0x80, 0xb9, 0x7c, 0x0c, 0x00, 0x00, 0x00, 0x48, 0x89, 0xce, 0x48, 0x89, 0xd7, 0x44,
];
/// The second prompt text builder (`rcx` = the widget, `rdx` = the prompt),
/// detoured like `0x47e480` to note `rdx`.
const PROMPT_TEXT_2: usize = 0x00b1_ea80;
const PROMPT_TEXT_2_CODE: [u8; 0x20] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x78,
    0x48, 0x89, 0xd7, 0x48, 0x89, 0xce, 0x8b, 0x52, 0x68, 0x8b, 0x86, 0xdc, 0x02, 0x00, 0x00, 0x85,
];
/// `push r15; push r14; push r13` (both fillers).
const FILLER_PROLOGUE: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55];
/// The action of a pair (`rcx` = records, `edx` = user, `r8` = out, `r9w` =
/// id, 5th = user byte), detoured (the whole function is compared).
const ACTION_TOKEN: usize = 0x00bb_77e0;
/// `push rsi; sub rsp, 0x20`.
const ACTION_TOKEN_PROLOGUE: [u8; 5] = [0x56, 0x48, 0x83, 0xec, 0x20];
const ACTION_TOKEN_CODE: [u8; 0x2f] = [
    0x56, 0x48, 0x83, 0xec, 0x20, 0x44, 0x89, 0xc8, 0x44, 0x8a, 0x4c, 0x24, 0x50, 0x4c, 0x89, 0xc6,
    0x41, 0x89, 0xc0, 0xe8, 0xd8, 0x45, 0x46, 0x04, 0x48, 0x85, 0xc0, 0x74, 0x08, 0x8b, 0x80, 0x28,
    0x01, 0x00, 0x00, 0xeb, 0x02, 0x31, 0xc0, 0x89, 0x06, 0x48, 0x83, 0xc4, 0x20, 0x5e, 0xc3,
];

static ORIGINAL_PROMPT_TEXT: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_WORLD_PROMPT: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_PROMPT_TEXT_2: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_ACTION_TOKEN: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// The prompt `0xbb75b0` works on now, on this thread.
    static PROMPT: Cell<usize> = const { Cell::new(0) };
    /// The prompt `0x47e480` / `0xb1ea80` is filling on this thread (their `rdx`).
    static WORLD: Cell<usize> = const { Cell::new(0) };
}

type PromptTextFn = unsafe extern "C" fn(usize, usize, usize, usize);
type ActionTokenFn = unsafe extern "C" fn(usize, usize, *mut u32, u32, usize);

/// In place of `0xbb75b0`: notes the prompt for this thread, then the title's.
unsafe extern "C" fn prompt_text_hook(prompt: usize, a2: usize, a3: usize, a4: usize) {
    let before = PROMPT.with(|p| p.replace(prompt));
    let original = ORIGINAL_PROMPT_TEXT.load(Ordering::Acquire);
    // SAFETY: the detour stored the copy before the hook could be reached;
    // the title's arguments.
    unsafe { std::mem::transmute::<usize, PromptTextFn>(original)(prompt, a2, a3, a4) };
    PROMPT.with(|p| p.set(before));
}

/// In place of `0x47e480`: notes the prompt it fills for this thread, then the title's.
unsafe extern "C" fn world_prompt_hook(world: usize, prompt: usize, a3: usize, a4: usize) {
    let before = WORLD.with(|p| p.replace(prompt));
    let original = ORIGINAL_WORLD_PROMPT.load(Ordering::Acquire);
    // SAFETY: the detour stored the copy before the hook could be reached;
    // the title's arguments (the 4th register is passed through unread).
    unsafe { std::mem::transmute::<usize, PromptTextFn>(original)(world, prompt, a3, a4) };
    WORLD.with(|p| p.set(before));
}

/// In place of `0xb1ea80`: notes the prompt (its `rdx`) for this thread, then the title's.
unsafe extern "C" fn prompt_text_2_hook(widget: usize, prompt: usize, a3: usize, a4: usize) {
    let before = WORLD.with(|p| p.replace(prompt));
    let original = ORIGINAL_PROMPT_TEXT_2.load(Ordering::Acquire);
    // SAFETY: the detour stored the copy before the hook could be reached;
    // the title's arguments (the 4th register is passed through unread).
    unsafe { std::mem::transmute::<usize, PromptTextFn>(original)(widget, prompt, a3, a4) };
    WORLD.with(|p| p.set(before));
}

/// In place of `0xbb77e0`: the title's, then the prompt's text for the
/// routes by prompt.
unsafe extern "C" fn action_token_hook(records: usize, user_now: usize, out: *mut u32, id: u32, user: usize) {
    let original = ORIGINAL_ACTION_TOKEN.load(Ordering::Acquire);
    // SAFETY: as above.
    unsafe { std::mem::transmute::<usize, ActionTokenFn>(original)(records, user_now, out, id, user) };
    // SAFETY: the title's out slot, just written.
    let hash = if out.is_null() { 0 } else { unsafe { out.read_unaligned() } };
    // Esc by prompt: a prompt of an Esc "back" is being built.
    crate::keymap::note_esc_back(hash, crate::keymap::EscSeen::Prompt);
    if hash != 0 && crate::keymap::prompt_watched(hash) {
        crate::keymap::note_prompt(hash, &prompt_text_now());
    }
}

/// The first text (`+0x38`) of the prompts this thread's builders work on now.
fn prompt_text_now() -> String {
    let mut text = String::new();
    for prompt in [PROMPT.with(Cell::get), WORLD.with(Cell::get)] {
        if prompt != 0 {
            // SAFETY: the prompt a builder of this thread is filling now.
            text.push_str(&unsafe { prompt_string(prompt, 0x38) });
            text.push(' ');
        }
    }
    text
}

/// A string of the prompt: inline when its 16th byte has the high bit set.
///
/// # Safety
/// `prompt` is the title's live prompt (`0xbb75b0` reads the same fields).
unsafe fn prompt_string(prompt: usize, at: usize) -> String {
    let limit;
    let mut buf = [0u8; 96];
    // SAFETY: the prompt's 16-byte string field (by contract): its 15 inline
    // bytes are read in place, and a pointer the title keeps there is read
    // through `crate::memcheck` (the string of a prompt still being filled:
    // a page gone fails the read instead of faulting).
    unsafe {
        let inline = ((prompt + at + 0xf) as *const i8).read() < 0;
        let text = if inline { prompt + at } else { ((prompt + at) as *const usize).read_unaligned() };
        if text < 0x1_0000 {
            return String::new();
        }
        limit = if inline { 15 } else { 96 };
        if inline {
            std::ptr::copy_nonoverlapping(text as *const u8, buf.as_mut_ptr(), 15);
        } else if !crate::memcheck::read_bytes(text, &mut buf) {
            return String::new();
        }
    }
    let bytes: Vec<u8> = buf[..limit].iter().copied().take_while(|&b| b != 0).collect();
    // The player's language: UTF-8 as the title keeps it.
    String::from_utf8_lossy(&bytes).chars().filter(|c| !c.is_control()).collect()
}


fn image_size(base: usize) -> usize {
    // SAFETY: a mapped image keeps its headers.
    unsafe {
        let nt = base + ((base + 0x3c) as *const u32).read_unaligned() as usize;
        ((nt + 0x50) as *const u32).read_unaligned() as usize
    }
}

fn bytes_match(base: usize, rva: usize, expected: &[u8]) -> bool {
    if rva.saturating_add(expected.len()) > image_size(base) {
        return false;
    }
    // SAFETY: inside the mapped image, whose headers gave its size.
    unsafe { std::slice::from_raw_parts((base + rva) as *const u8, expected.len()) == expected }
}

/// Places the hooks when the key table routes a key by a prompt on screen
/// and the code is build 1.0.2.1's.
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(base: usize) {
    if !crate::keymap::prompt_routes_wanted() && !crate::keymap::esc_by_prompt_wanted() {
        return;
    }
    let checks: [(&str, usize, &[u8]); 2] = [
        ("bb75b0 (prompt text)", PROMPT_TEXT, &PROMPT_TEXT_CODE),
        ("bb77e0 (action of a pair)", ACTION_TOKEN, &ACTION_TOKEN_CODE),
    ];
    if let Some(&(what, rva, _)) = checks.iter().find(|&&(_, rva, code)| !bytes_match(base, rva, code)) {
        tracing::warn!(
            at = format_args!("{:#x}", PREFERRED + rva),
            function = what,
            "prompt routes: not build 1.0.2.1's code: the keys routed by prompt keep the table's own action"
        );
        return;
    }
    // The prompt fillers whose prompt (`rdx`) is noted for the text (optional:
    // a build without them keeps the rest).
    let fillers: [(&str, usize, &[u8], usize, &AtomicUsize); 2] = [
        ("47e480 (world prompt)", WORLD_PROMPT, &WORLD_PROMPT_CODE, world_prompt_hook as *const () as usize, &ORIGINAL_WORLD_PROMPT),
        ("b1ea80 (prompt text 2)", PROMPT_TEXT_2, &PROMPT_TEXT_2_CODE, prompt_text_2_hook as *const () as usize, &ORIGINAL_PROMPT_TEXT_2),
    ];
    for (what, rva, code, hook, original) in fillers {
        if !bytes_match(base, rva, code) {
            tracing::warn!(function = what, "prompt routes: not build 1.0.2.1's code: this builder's prompts are not seen");
            continue;
        }
        // SAFETY: the caller's promise; whole instructions without branches
        // or RIP-relative operands, at the function's entry
        // (`push r15; push r14; push r13`).
        if let Err(e) = unsafe { larp_loader::detour(base + rva, &FILLER_PROLOGUE, &[], hook, original) } {
            tracing::warn!(function = what, error = %e, "prompt routes: hook not placed: this builder's prompts are not seen");
        }
    }
    let hooks: [(&str, usize, &[u8], usize, &AtomicUsize); 2] = [
        ("bb75b0 (prompt text)", PROMPT_TEXT, &PROMPT_TEXT_PROLOGUE, prompt_text_hook as *const () as usize, &ORIGINAL_PROMPT_TEXT),
        ("bb77e0 (action of a pair)", ACTION_TOKEN, &ACTION_TOKEN_PROLOGUE, action_token_hook as *const () as usize, &ORIGINAL_ACTION_TOKEN),
    ];
    for (what, rva, prologue, hook, original) in hooks {
        // SAFETY: the caller's promise; whole instructions without branches
        // or RIP-relative operands, at the function's entry.
        if let Err(e) = unsafe { larp_loader::detour(base + rva, prologue, &[], hook, original) } {
            tracing::warn!(function = what, error = %e, "prompt routes: hook not placed: the keys routed by prompt keep the table's own action");
            return;
        }
    }
    tracing::info!(
        action_token = format_args!("{:#x}", PREFERRED + ACTION_TOKEN),
        "prompt routes: hooks placed: the prompts of the key table's routes by prompt are noted (no line per prompt)"
    );
}
