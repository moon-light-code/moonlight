# Frame Warp experiments

VODKA uses NVIDIA NGX directly for Frame Warp. It looks for the optional `nvngx_latewarp.dll` at startup. The Streamline Latewarp bridge is unnecessary. These changes include no runtime binaries or downloader.

The camera controls, mirrored margins and field experiment adapt [tomk134's fw4 patch](https://github.com/tomk134/vodka-fw/tree/02792df2492a711c77b4903384f251dcb30741f6) for VODKA's presentation path.

## Enable NVIDIA Reflex 2 Frame Warp

Frame Warp defaults to off. The launcher, F10 menu and generated settings file omit this experimental option, so you need to add the key yourself.

1. In the Windows launcher, find **Settings → Folders → Data Directory** (under **Game & Paths** in v0.7.1). Close the game and open `settings.ini` in that directory.
2. In your test profile, add `frame_warp = on` under `[picture]`. If the key already exists, edit that line. We recommend starting with frame generation off to test Frame Warp on its own. See `LARP_FRAME_WARP_WITH_FG` below for the experimental combination.
3. Start the game. Look for `frame warp: mode changed` with `Reflex 2` in the log to confirm the setting was read. A separate `frame warp (Reflex 2): NGX feature 15 created` message confirms feature creation.

To turn Frame Warp off, remove the line or set `frame_warp = off` and restart the game.

### Where VODKA looks for the DLL

VODKA uses the first `nvngx_latewarp.dll` it finds. It checks these locations in order.

1. Folders set by `LARP_LATEWARP_PATH`, `LARP_DLSS_PATH` and `LARP_STREAMLINE_DIR`, in that order. Unset or blank values are skipped.
2. The folder containing `vodka.exe`, then its `dlss/` and `streamline/` subfolders.
3. NVIDIA's local model cache under `C:\ProgramData\NVIDIA\NGX\models\latewarp`, including a limited search of subfolders.

Restart the game after changing the DLL location. VODKA caches the search result for the process.

## Optional tuning

Set environment overrides before starting the process. Remove them and restart to restore the tuning defaults.

| Variable | Default | Effect |
| --- | --- | --- |
| `LARP_FRAME_WARP_ORBIT` | 1 | Scales third-person translation from 0 to 1. Zero keeps the eye stationary. |
| `LARP_FRAME_WARP_PITCH` | 1 | Scales predicted residual stick pitch from 0 to 1. Mouse motion and observed camera changes remain intact. |
| `LARP_FRAME_WARP_EDGE_PAD` | 0 | Mirrors color and depth at each edge before warping and crops afterward. Values are output pixels per edge, rounded down to multiples of 8 and capped at 256. Try 96 in isolation. Mirrored edges can duplicate objects. |
| `LARP_FRAME_WARP_WITH_FG` | 0 | Allows the existing experimental combination with DLSS Frame Generation. |
| `LARP_FRAME_WARP_FG_FIELD` | 0 | Set to 1 with the preceding switch and DLSS-G active to test a bidirectional distortion field. Forces rotation only. |

The mirrored path tracks at most two padded sizes and eight in-flight descriptor ranges. An unsupported layout or busy range falls back to the original warp. A failed evaluation leaves the picture unwarped.

The field maps both directions between the original camera and the displayed camera. The depth and motion vectors stay in rendered coordinates. After the first field, stationary frames write zero offsets. A refused field disables corrected warping until resize or restart. If Streamline rejects the tags, that frame uses the ordinary presentation path and skips generation.

[NVIDIA's Reflex 2 guide](https://www.nvidia.com/en-us/geforce/news/reflex-2-the-finals-pc-latency-optimization-guide/) lists a compatibility restriction with DLSS Frame Generation. The field follows the [Streamline normalized UV example](https://github.com/NVIDIA-RTX/Streamline/blob/v2.14.16/docs/ProgrammingGuideDLSS_G.md#54-bidirectional-distortion-field-buffer-generation-code-sample). [Issue 63](https://github.com/NVIDIA-RTX/Streamline/issues/63) concerns how the plugin interprets non-unit motion scales. The combination remains experimental.

## Verification

```powershell
cargo test --locked --offline -p larp-gpu --lib -- framewarp:: dlssfg::tests streamline::tests pipeline::manifest::tests
cargo test --locked --offline -p larp-gpu --lib framewarp::field::tests::gpu_rotation_and_identity_match_reference -- --ignored --nocapture --test-threads=1
```

The second command requires an NVIDIA D3D12 adapter. It checks both directions at every texel and checks for stale offsets on the next frame. It runs independently of the game and DLSS-G.

For live checks, use the same camera turns, input device and resolution with one change per run. Inspect HUD stability, screen edges, near characters, rapid direction reversals and stops. Test resizing, Alt-Tab, toggling generation and repeated changes in render size. Record allocation pressure and verify that generation resumes after a rejected frame. Check generation on a supported RTX 40 or newer card. Measure input-to-display latency independently. The F9 GPU timer covers the warp and any padding, excludes the subsequent field pass and cannot measure end-to-end latency.
