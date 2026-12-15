# CPU tuning on Linux (Wine/Proton), 6-core/12-thread CPUs

This fork's branch `cpu-wine-tuning` targets the case where the layer runs under Wine on a
6C/12T CPU (measured rig: Ryzen 5 7600X, RX 7900 XT, Soda/Wine runner with fsync, vkd3d-proton)
and the game is CPU-bound: frame rate falls as draws per frame rise
(about 58 fps below 3k draws, 51 at 5–7k, 44–46 above 7k; `linux/fps-summary.py` on stock v0.7.3 logs).

## Against stock v0.7.5

12-minute unattended gameplay runs, 3 per build (stock: 3 usable of 4, one never got past the account screen).
Each build's gameplay samples are pooled and compared at equal draw counts, because the runs did not spend the
same time in heavy scenes. The branch build is this PR's code merged with v0.7.5.

| Draws per frame | stock v0.7.5 fps (median / slowest 10%) | this branch (median / slowest 10%) | gain |
|---|---|---|---|
| 3–5k | 51.5 / 49.0 | 52.5 / 50.4 | +1.9% |
| 5–7k | 50.2 / 48.3 | 51.2 / 49.1 | +2.0% |
| 7k and up | 41.5 / 38.0 | 42.8 / 40.0 | +3.1% (slowest 10%: +5%) |
| frame time vs draws fit, fps at 4k / 6k / 8k | 52.9 / 49.2 / 46.0 | 54.1 / 50.1 / 46.7 | +1.5–2.3% |

About 2–3% faster, most in heavy scenes and in the slowest frames. Every per-run result of the branch at 5–7k
draws (50.8–51.8 fps) is above every stock run in that range (50.0–50.4), and the same holds above 7k draws.
Against v0.7.3 the gain was about 6% (below): v0.7.5's own scheduler changes already take part of it.

## Against stock v0.7.3 (same scene, 12-minute unattended runs, `linux/fps-summary.py --min-draws 3000`)

| Build / settings | median fps | 10th pct | worst 5 s | fit at 8k draws |
|---|---|---|---|---|
| stock v0.7.3 | 47.4 | 36.3 | 12.9 | 43.2 |
| this branch, 6 translators (before the Wine default) | 46.2 | 38.4 | 21.9 | 46.1 |
| this branch + `LARP_THIN_THREADS=4` | 51.1 | 42.7 | 38.9 | 48.2 |
| this branch + 4 translators + `LARP_SUBRENDER_WORKERS=5` | 49.3 | 42.4 | 39.4 | 46.5 |
| this branch + `LARP_THIN_THREADS=3` | 51.3 | 41.6 | 36.8 | 47.2 |
| **this branch, defaults (4 translators under Wine)** | **51.9** | **42.1** | **40.6** | **48.3** |

The run-level median of the second row is lower because that run spent more time in heavier scenes. Compared at
equal draw counts it is about 6% faster than stock.

### PGO (`linux/build-pgo.sh`), interleaved A B A B A B, 3 runs each, same commit

| Build | median fps | 10th pct | worst 5 s | preparing | frame time at 6k draws | at 8k draws |
|---|---|---|---|---|---|---|
| release | 48.5 | 40.3 | 36.2 | 6.03 ms | 19.59 ms | 21.17 ms |
| **PGO** (profile from 3 gameplay runs) | **49.9** | **44.5** | **38.1** | **5.57 ms** | **19.45 ms** | **20.58 ms** |

Averages of the three runs per build. At equal draws, PGO cuts frame time by 0.7% at 6k draws and 2.8% at 8k, below
the 3% bar set beforehand. The tail is clearly better: the worst PGO run's 10th percentile (43.5 fps) is above the
best release run's (42.6), and the cost per 1k draws falls from 0.69–0.96 ms to 0.53–0.60 ms in every run.
No errors in any run. It is worth it for a local build. Remember that any source change needs a fresh profile.

A system-wide `perf` profile during gameplay shows all 12 hardware threads busy (idle about 1.5%). The layer itself
takes about 31% of all CPU samples, and the 4 translators run at about 70% of a core each. On this CPU, then, any
CPU time the layer saves goes back to the title. To profile, run `sudo sysctl kernel.perf_event_paranoid=-1`, then
`perf record -a -F 199`. Map instruction pointers in `[0x140000000, +SizeOfImage)` to `vodka.exe`, and resolve them
with `llvm-symbolizer --obj=vodka.exe`, which reads the PDB beside it.

## What changed in code

| Change | Where | Why |
|---|---|---|
| `host::short_sleep`: a non-alertable `NtDelayExecution` under Wine | `larp-gpu/src/host.rs` | On Windows, `std::thread::sleep` creates, sets, waits on and closes a high-resolution waitable timer each call. Under Wine, each of those is a wineserver round trip, and that single server thread also serves the title's own synchronisation. |
| The queue value-watch poll (every 100 µs while a queue stands at a memory wait) uses `short_sleep` | `larp-gpu/src/queue.rs` | This removes up to ~40k wineserver requests/s while a queue waits on title memory. |
| Frame-cap wait: `short_sleep` plus a 250 µs spin tail under Wine (was 1.5 ms); `LARP_FRAME_SPIN_US` overrides it | `larp-gpu/src/frame.rs` | Wine's in-process sleep overshoots by tens of µs, so 1.5 ms of spinning per frame was wasted on a core. Windows behaviour is unchanged. |
| List translators default to `LARP_THIN_PRIORITY=normal` under Wine | `larp-gpu/src/list/thin.rs` | Every demand boost and reset is a `SetThreadPriority` server call. Wine does not renice without extra rights, so the boost changed nothing on the Linux scheduler. An explicit `LARP_THIN_PRIORITY` still wins. |
| XMA decoder threads park until woken when their partition has no enabled voice | `larp-hle/src/modules/audio.rs` | Two TIME_CRITICAL threads woke 500×/s each and locked every slot even in silence. Only `enable` creates a voice, and it unparks the owner. |
| `TARGETS_AT` is an `RwLock` (was `Mutex`) | `larp-gpu/src/resource.rs` | Every translator reads it for each placed texture view (`alias_of`). Only target creation and release write it. |
| `CopyDescriptors` reads ranges in place (no two `Vec`s per call) | `larp-gpu/src/descriptor.rs` | This runs on the title's threads. |
| Under Wine, list translators default to a third of the logical processors (4 on 12 threads; was half, 6) | `larp-gpu/src/list/thin.rs` | Measured above. `LARP_THIN_THREADS` still overrides. |
| Opt-in `LARP_CRT_MEM=1`: AVX2 `memcpy`/`memmove`/`memset` for the title's CRT imports | `larp-hle/src/modules/crtmem.rs` | The perf profile put game job threads at 2–9% in Wine's SSE2 copy loops. AVX2 is 1.4–2.5× faster up to 16 KiB. One gameplay run showed no fps change beyond noise, so it is off by default. Tested natively over 345k cases against `std`. |
| `[profile.local]` (`codegen-units = 1`) and `VODKA_PROFILE` in `linux/build.sh` | `Cargo.toml`, `linux/build.sh` | Machine-tuned local builds. |

## Environment to A/B in the bottle (no rebuild needed)

Add these to the bottle's environment variables one group at a time. Play the same route for at least
3 minutes, then compare with `python3 linux/fps-summary.py old/Vodka_play.log new/Vodka_play.log`.

1. `LARP_THIN_PRIORITY=0`: the same as the code change above, usable on the stock build.
2. `LARP_THIN_THREADS=4` (default 6 here). Six translators plus six recording threads already fill
   all 12 hardware threads before the title's job threads, vkd3d-proton's submit threads, audio and
   streaming. Try 4, then 5.
3. `LARP_SUBRENDER_WORKERS=5` (default 6 here). 5 is the title's own count and keeps its async-compute
   path on, which RDNA3 handles well.
4. `LARP_AUDIO_LOGICAL_CAP=8`: 2 APU + 1 DSP workers instead of 3 + 1.

Tools around the game:

- Enable **gamemode** in the bottle (it is off). With the `performance` governor already set, its gains
  are the CPU and I/O priority and the scheduler tweaks it applies to the game process.
- `frame_rate=60` in `settings.ini` caps the title at 60 real frames. Below the cap the game is CPU-bound, so the
  cap only matters in light scenes. Raising it gives more fps there and more CPU load everywhere.
- Keep `LARP_CARD_TIMES` and `LARP_THIN_TRACE_MS` off outside measurements: they add clock reads to hot paths.

## Building on Linux

Building needs `rustup` (toolchain from `rust-toolchain.toml` plus the `x86_64-pc-windows-msvc` target),
`cargo-xwin`, LLVM 19 or newer (`clang-cl`, `llvm-lib`, `lld-link`, `llvm-ar`; the MSVC headers reject older clang) and DXC.
See `linux/README.md` (measured with LLVM 23.1.7 from the official release and DXC v1.8.2505.1). For a binary only
for this machine:

```sh
RUSTFLAGS="-C target-cpu=znver4" VODKA_PROFILE=local bash linux/build.sh
```

The output is `target/x86_64-pc-windows-msvc/local/vodka.exe`. The znver4 binary will not start on CPUs older than Zen 4.

For a profile-guided build see `linux/build-pgo.sh` and [`optimisations/build-tuning.md`](optimisations/build-tuning.md).

## Not done yet

Proposals, with evidence and fix sketches, are in [`optimisations/`](optimisations/README.md). Two
earlier notes here were checked and dropped: `XTaskQueueSubmitDelayedCallback` makes fewer than 64
calls in a 12-minute gameplay run, and the per-draw deferred mutex is per list, so it causes no traffic
between translators.
