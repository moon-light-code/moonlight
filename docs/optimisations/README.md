# Optimisation proposals (CPU-bound Wine rigs)

Findings from reviewing the code after the Wine tuning and PGO work on `cpu-wine-tuning`.
Measured state and methods are in [`../linux-cpu-tuning.md`](../linux-cpu-tuning.md). Every item
was a proposal when written; see the switch tables below for what is implemented. Measure before and after with `linux/fps-summary.py --min-draws 3000` over
interleaved runs.

Suggested order, highest expected gain per effort first:

| # | Proposal | Kind | Effort | Expected |
|---|---|---|---|---|
| 1 | [Coalesce per-draw refresh steps](refresh-coalescing.md) | CPU, submit thread | medium | several ms/frame of `preparing` at 6k+ draws |
| 2 | [gameinput sleeps through `short_sleep`](wine-sleeps-and-threads.md) | wineserver | trivial | ~1k fewer server requests/s |
| 3 | [Small per-draw costs](per-draw-small-costs.md) (Arc clones, rt hooks, scratch Vecs) | CPU, translators | small | small each, less cache-line traffic |
| 4 | [Range invalidation instead of an epoch per title copy](copy-epoch-ranges.md) | CPU + driver | medium | medium to high if copies interleave with draws |
| 5 | [GPU and driver call churn](gpu-and-driver.md) (vertex buffers, descriptor re-creation, vkd3d options) | driver CPU | small to medium | depends on 4 |
| 6 | [Build tuning after PGO](build-tuning.md) (codegen-units, znver4, CSPGO) | build | small | 0–3% each |

Remember that any code change needs a fresh PGO profile when PGO builds are in use.

## A/B switches

Items 1, 3, 4 and the vertex-buffer part of 5 are implemented. Each behaviour change can be
turned off at run time, so one build serves both sides of an A/B:

| Switch | Off restores | From |
|---|---|---|
| `LARP_REFRESH_COALESCE=0` | one step per refresh ask | [refresh-coalescing.md](refresh-coalescing.md) |
| `LARP_REFRESH_GAP=<bytes>` | (tuning, default 0) join plain refreshes up to this far apart | [refresh-coalescing.md](refresh-coalescing.md) |
| `LARP_COPY_EPOCH_RANGES=0` | an epoch per title copy | [copy-epoch-ranges.md](copy-epoch-ranges.md) |
| `LARP_VERTEX_DIFF=0` | every vertex slot set from 0 at each recording | [gpu-and-driver.md](gpu-and-driver.md) |
| `LARP_RT_HEAP_MEMO=0` | full heap-structure pass per dispatch | [per-draw-small-costs.md](per-draw-small-costs.md) |

Still proposed (item 2, Wine only):

| Proposed switch | Off would restore | From |
|---|---|---|
| `LARP_INPUT_SHORT_SLEEP=0` | `std::thread::sleep` in the input threads | [wine-sleeps-and-threads.md](wine-sleeps-and-threads.md) |
| `LARP_SERIAL_DETILE=0` / `=1` | detile helper threads under Wine / none anywhere | [wine-sleeps-and-threads.md](wine-sleeps-and-threads.md) |

The reference-borrowing changes in [per-draw-small-costs.md](per-draw-small-costs.md) have no
switch: they change no behaviour, only `Arc` traffic.

## Measured

Ryzen 5 7600X, RX 7900 XT, Wine, the same save, 3+3 interleaved 12-minute runs, all four items
on against the build without them. `preparing` (submit-thread CPU work per frame, median) fell
about 9%, from 5.6 to 5.1 ms. Frame time at equal draw counts did not change measurably: the
per-run fits at 6k draws average 19.50 ms without and 19.52 ms with, and runs of one build differ
by up to 8% because the scene differs between runs. On this rig the title, not the layer, sets
the frame rate. Rigs with fewer cores or a slower CPU have less headroom and may see more.

A quick correctness pass for the risky two: a driving scene with everything on,
then with `LARP_COPY_EPOCH_RANGES=0`, watching for flicker or wrong textures (stale caches).
