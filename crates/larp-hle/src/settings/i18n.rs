//! Display strings for the F10 menu. INI keys and values come from the game settings.
//! Each locale has a UTF-8 TSV catalog with a key, a label and an optional description.

mod catalog;

use catalog::Language;
use larp_game::settings::When;
use larp_gpu::overlay::Tone;

pub(super) fn enabled() -> bool {
    Language::current() != Language::En
}

pub(super) fn prewarm_current_locale() {
    let lang = Language::current();
    if lang == Language::En {
        return;
    }
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let text = lang.all_text();
        let _ = std::thread::Builder::new()
            .name("larp-overlay-font-prewarm".into())
            .spawn(move || larp_gpu::overlay::prewarm_text(&text));
    });
}

#[cfg(test)]
pub(super) fn simplified_chinese_pair(key: &str) -> (&'static str, &'static str) {
    let pair = Language::ZhCn.pair(key, ("", ""));
    assert!(
        !pair.0.is_empty() && !pair.1.is_empty(),
        "missing zh-CN setting or control: {key}"
    );
    pair
}

#[cfg(test)]
pub(super) fn simplified_chinese_text(key: &str) -> &str {
    Language::ZhCn.text(key, key)
}

pub(super) fn text<'text>(key: &str, fallback: &'text str) -> &'text str {
    Language::current().text(key, fallback)
}

pub(super) fn pair(
    key: &str,
    fallback: (&'static str, &'static str),
) -> (&'static str, &'static str) {
    Language::current().pair(key, fallback)
}

pub(super) fn title_heading() -> &'static str {
    text("Settings", "Settings")
}

pub(super) fn page_names() -> [&'static str; 3] {
    ["Picture", "Untested", "Controls"].map(|name| text(name, name))
}

pub(super) fn page_subtitle(page_idx: usize) -> &'static str {
    match page_idx {
        0 => text("subtitle_0", "Read in the title's code."),
        1 => text(
            "subtitle_1",
            "Read by the title; their effect on this host is not known.",
        ),
        _ => text(
            "subtitle_2",
            "Live Mouse & Keyboard (set in-game Controls preset to Classic).",
        ),
    }
}

pub(super) fn when_badge(when: When) -> (&'static str, Tone) {
    let (label, tone) = super::menu::when_text(when);
    (text(label, label), tone)
}

pub(super) fn when_detail(when: When) -> String {
    match when {
        When::Now => text("effect_now", "Takes effect at once.").to_owned(),
        When::Reset => text(
            "effect_reset",
            "Takes effect at once: the title makes its renderer's resources again.",
        )
        .to_owned(),
        When::Start(reason) => Language::current().message(
            "effect_start",
            "Takes effect at the next start ({reason}).",
            &[("reason", text(reason, reason))],
        ),
    }
}

pub(super) fn fov_text(label: &str) -> String {
    if let Some(value) = label.strip_suffix(" deg") {
        if matches!(Language::current(), Language::ZhCn | Language::ZhTw) {
            return format!("{value} 度");
        }
        if enabled() {
            return format!("{value}°");
        }
    }
    let key = match label {
        "First-person FOV" => "first_person_fov",
        "now" => "fov_now",
        _ => label,
    };
    text(key, label).to_owned()
}

pub(super) fn choice_text(label: &str) -> String {
    for prefix in ["default", "title"] {
        if let Some(inner) = label
            .strip_prefix(prefix)
            .and_then(|rest| rest.strip_prefix(" ("))
            .and_then(|rest| rest.strip_suffix(')'))
        {
            return format!("{} ({})", text(prefix, prefix), choice_text(inner));
        }
    }
    text(label, label).to_owned()
}

pub(super) fn binding_value(label: &str) -> String {
    if label.eq_ignore_ascii_case("none") {
        text("none", label).to_owned()
    } else {
        label.to_owned()
    }
}

pub(super) fn footer_hints(rebinding: bool, editing: bool, controls_page: bool) -> &'static str {
    if rebinding {
        text(
            "footer_rebind",
            "Press key or Mouse1-5   Esc cancel   Delete clear",
        )
    } else if editing {
        text(
            "footer_edit",
            "Left/Right choose   A/Enter set   B/Esc cancel",
        )
    } else if controls_page {
        text(
            "footer_controls",
            "Up/Down move  Left/Right tab  Enter edit/rebind  Esc close  F10 hide",
        )
    } else {
        text(
            "footer_picture",
            "Up/Down move   Left/Right page   A/Enter change   B/Esc close   F10 hide",
        )
    }
}

pub(super) fn fov_hints() -> &'static str {
    text(
        "fov_hints",
        "Left/Right adjust   Down reset   A/Enter save   B/Esc cancel",
    )
}

pub(super) fn save_error() -> &'static str {
    text(
        "save_error",
        "Could not save settings.ini. Check file access and try again.",
    )
}

pub(super) fn rebind_cancelled() -> &'static str {
    text("rebind_cancelled", "Rebind cancelled.")
}

pub(super) fn mnk_inactive_note() -> &'static str {
    text(
        "mnk_inactive_note",
        "Mouse & Keyboard inactive (check Enabled=1 or bindings.ini syntax).",
    )
}

pub(super) fn listening_placeholder() -> &'static str {
    text("listening_placeholder", "[ Press key... ]")
}

pub(super) fn listening_badge() -> &'static str {
    text("listening_badge", "listening")
}

pub(super) fn rebind_badge() -> &'static str {
    text("rebind_badge", "rebind")
}

pub(super) fn env_badge() -> &'static str {
    text("env_badge", "environment")
}

pub(super) fn rebind_effect_prompt() -> &'static str {
    text(
        "rebind_effect_prompt",
        "Press any keyboard key or Mouse1..Mouse5 to bind. Esc cancels; Delete clears.",
    )
}

pub(super) fn controls_effect_detail() -> &'static str {
    text(
        "controls_effect_detail",
        "Applies immediately and saves to bindings.ini. Hotkeys: F5 on-foot, F6 cursor, F8 auto-center, [/] sens.",
    )
}

pub(super) fn bindings_inactive_status() -> &'static str {
    text(
        "bindings_inactive_status",
        "Inactive: Mouse & Keyboard disabled (LARP_MNK=0, Enabled=0, or invalid bindings.ini).",
    )
}

pub(super) fn no_hooks_status() -> &'static str {
    text(
        "no_hooks_status",
        "No hooks for this build: the title's settings are not changed.",
    )
}

pub(super) fn cleared_binding(label: &str, file: &str) -> String {
    Language::current().message(
        "cleared_binding",
        "Cleared {label} (saved {file}).",
        &[("label", label), ("file", file)],
    )
}

pub(super) fn clear_failed(label: &str, err: &str) -> String {
    Language::current().message(
        "clear_failed",
        "Cleared {label}, could not save ({err}).",
        &[("label", label), ("err", err)],
    )
}

pub(super) fn bound_ok(label: &str, key_name: &str, file: &str) -> String {
    Language::current().message(
        "bound_ok",
        "Bound {label} -> {key_name} ({file}).",
        &[("label", label), ("key_name", key_name), ("file", file)],
    )
}

pub(super) fn bind_failed(label: &str, key_name: &str, err: &str) -> String {
    Language::current().message(
        "bind_failed",
        "Could not bind {label} -> {key_name} ({err}).",
        &[("label", label), ("key_name", key_name), ("err", err)],
    )
}

pub(super) fn saved_setting(name: &str, value: &str, file: &str) -> String {
    Language::current().message(
        "saved_setting",
        "{name} -> {value} ({file})",
        &[("name", name), ("value", value), ("file", file)],
    )
}

pub(super) fn saved_prompt(value: &str, file: &str) -> String {
    Language::current().message(
        "saved_prompt",
        "Prompt mode -> {value} (next start, {file})",
        &[("value", value), ("file", file)],
    )
}

pub(super) fn save_failed(err: &str) -> String {
    Language::current().message(
        "save_failed",
        "Could not save bindings.ini ({err}).",
        &[("err", err)],
    )
}

pub(super) fn reset_ok(file: &str) -> String {
    Language::current().message(
        "reset_ok",
        "Reset controls to defaults ({file}).",
        &[("file", file)],
    )
}

pub(super) fn reset_failed(err: &str) -> String {
    Language::current().message(
        "reset_failed",
        "Could not reset bindings.ini ({err}).",
        &[("err", err)],
    )
}

pub(super) fn env_locked_note(var: &str) -> String {
    Language::current().message(
        "env_locked_note",
        "Fixed by {var} in the environment: not changed here.",
        &[("var", var)],
    )
}

pub(super) fn env_locked_detail(var: &str, text: &str) -> String {
    Language::current().message(
        "env_locked_detail",
        "Fixed by {var}={text} in the environment; the file's value is not used.",
        &[("var", var), ("text", text)],
    )
}

pub(super) fn this_run_note(text: &str) -> String {
    Language::current().message("this_run_note", "This run: {text}.", &[("text", text)])
}

pub(super) fn bind_effect_detail(default_text: &str) -> String {
    Language::current().message(
        "bind_effect_detail",
        "Default: {default_text}. Applies immediately and saves to bindings.ini.",
        &[("default_text", default_text)],
    )
}

pub(super) fn bindings_file_status(path: &str) -> String {
    Language::current().message("bindings_file_status", "File: {path}", &[("path", path)])
}
