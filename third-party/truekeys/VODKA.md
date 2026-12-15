# TrueKeys in VODKA

This is [TrueKeys](https://github.com/FiveNine/truekeys) 0.4.4 (GPL-3.0, see
`LICENSE`) built into VODKA's runtime instead of shipped as a stand-in DLL.
Everything that differs from upstream is listed here; keep it up to date.

## Build

- `crates/runtime` builds as an **rlib** (not a cdylib) and VODKA enables its
  `vodka` feature (`crates/host`, `crates/controls` too). With it:
  - `no_std` is lifted, so the crates use std's allocator and panic handling;
  - the runtime's `#[global_allocator]` and `#[panic_handler]` are not built
    (VODKA's binary has its own);
  - `host/src/mem.rs` is not built: its `memcpy`/`memset` and, above all, its
    no-op `__CxxFrameHandler3` would replace the CRT's and stop Rust unwinding;
  - the runtime's build script skips the stand-in DLL link arguments.
- VODKA's workspace excludes this folder (`Cargo.toml` `exclude`), so these
  crates keep their own workspace manifest and upstream versions.

## Running it from VODKA

- `larp_hle::truekeys` starts the runtime on the mapped title image before the
  title runs (app `run.rs`, after imports are bound) with
  `truekeys_start(image_base)`, and passes the original import directory
  (`set_import_dir`, from `larp_game::truekeys::Offsets`).
- TrueKeys' files live in `truekeys\` beside `vodka.exe`. The runtime sets
  `LARP_TRUEKEYS_DIR`, and `host/src/sys.rs` checks that folder first. VODKA
  writes `truekeys.ini` and `input_icons_truekeys.gfx` there when missing
  (embedded from this folder's `config/` and `assets/built/`).
- The launcher sets `LARP_TRUEKEYS=1` and passes `LARP_MOUSE_RAW_THREAD=0`
  (TrueKeys needs `WM_INPUT` on the game window). VODKA's own keyboard & mouse
  mode is off while it is set, without editing `bindings.ini`.

## Keyboard and pad together

- `host/src/coexist.rs` holds one flag, set by VODKA from the device used last
  (`larp_hle::truekeys::set_pad_in_use`).
- `controls/src/lib.rs`, the native-keybinding step: while the pad is in use,
  TrueKeys' key source lists are restored (the pad drives its actions again)
  and no new ones are installed. Back on the keyboard they are installed again.
- `controls/src/hooks.rs`, `host_pad_dropped`: the host's pad writes are kept
  while the pad is in use, so `host_pad` does not need to change.
- `runtime/src/glyphs.rs`: while the pad is in use, the prompt hooks leave the
  game's icons (`icon_resolve`, `button_icon`, `action_icons`, snap gun) as the
  game made them. Key caps come back with the keyboard.
- `controls/src/lib.rs`, the `vodka::check` call: it runs with `vodka = false`,
  so it only puts back a line TrueKeys changed earlier; VODKA owns the mode.
