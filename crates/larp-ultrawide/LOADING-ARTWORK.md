# Experimental layered loading artwork

Port of Darner Ultrawide 1.0.5 (Build 139) by Crazy Potato / Elza Walker + Ai, with scene composition tested with Piper. Based on VI-Ultrawide by outcome. GPL v3.

This is an optional extension to the built-in ultrawide crate, not a DXGI proxy. Existing behavior remains the default. Enable Ultrawide, then set `loading_art` in `ultrawide/uw-options.ini`:

| Value | Behavior |
| --- | --- |
| fit | Existing whole-stage fit (default) |
| fill | Existing zoom-to-cover |
| layered | Proportional foreground and companion shapes, full-width cropped background |
| layered_stretch | Same foreground correction, plus vertical compression of matched background shapes |

The custom Resolution path deliberately ignores the INI; to opt in there, launch VODKA from a shell with `$env:LARP_LOADING_ART = 'layered'` or `'layered_stretch'`. This override also works with the normal Ultrawide toggle; it does not enable Ultrawide by itself.

## Integration

Uses the effective VODKA UI dimensions, including HUD scale, rather than monitor dimensions. For 3840x1080 at default scale, the UI is 7680x2160 and foreground factor is 0.5. Builds a candidate before writing, removes the existing ShowAll/scissor detours only in the candidate, retains menu fit, chains existing SetViewport and HUD_UPDATE hooks, and rejects overlapping or byte-mismatched patches. Uses the existing VODKA startup Gate. Strict title fingerprint: PE timestamp 0x6AF783D4, image size 0xB06D000 (v1.0.2.1); no layered bypass for ignore_gamever. On candidate rejection the existing fit plan is retained. If a verified layered write fails after claiming the gate, startup aborts rather than proceed with partially written hooks.

43 foreground, 20 companion, 146 background signatures (209 total), including scene 02's car and palm shadow. The worker verifies movie/root identity before publishing a match; the affine hook checks shape bounds and modifies a composed 2D transform, leaving unrelated shapes and animations alone. It retains the original first/second loading-movie selection and 30-minute worker limit. Later loading scenes are not guaranteed to be corrected. No game assets or executables are included.

## Validation

Source port only: Windows compilation, Rust unit tests and runtime behavior have not yet been verified. The ordered signature tables were compared to Darner's production source. Test additions cover geometry, signature separation, patch chaining, parser, and generated detours.

From the repository root in PowerShell, with the upstream Rust/MSVC/DXC prerequisites:

```powershell
cargo test --locked --target x86_64-pc-windows-msvc -p larp-ultrawide
cargo build --release --locked --target x86_64-pc-windows-msvc -p larp --bin vodka
```

1. Compare fit, fill and layered at 3840x1080 with the same HUD settings.
2. Check console for layered installation or fallback; installation alone does not establish an artwork match. Observe startup, Press Start, first/second loading movie, and gameplay. Capture screenshots and crash reports if applicable.
3. Repeat for layered_stretch, 3440x1440 and 5120x1440; verify HUD/minimap and pause map. Test a custom preset with the environment override.
4. Check ordinary 16:9 and stock defaults remain unchanged. Revert to fit on any issue.

Source reference: Darner production loading hooks, [release branch](https://github.com/iCrazy-Potato/ChatgptShare/tree/darner-ultrawide-release), patches.rs blob cd2966223832ca15ba844a8032376803c4b932186ff1c98e0d5db6f62c1f6fcf. VODKA baseline ad61e45734ef790fe2de3f16e425eb566e48fc2d.
