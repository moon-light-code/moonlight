# Coalesce per-draw refresh steps before submission

**Kind:** CPU, submission thread. **Expected gain:** possibly several ms/frame at 6k+ draws.
**Effort:** medium. **Risk:** low to medium (ordering against title copies must stay exact).

## Status

Items 1–3 implemented in `host.rs` (`Deferred::refresh`), not yet measured:

- The submission's `Batch` already gathers every plain refresh of a copy into one span (and
  `Shadow::take_exact` joins exact ranges), flushing it only at a `Step::Copy`/`Run` and at a
  `Step::GpuWrite` of that copy. So the per-list map (`Deferred::latest`) is reset at the first two
  (`refreshes_end`, where `refreshed.clear()` ran) and drops the copy's entries at the third
  (`defer_gpu_write`). Inside those bounds, widening an earlier step does the same work at submission.
- Plain refreshes merge when the ranges overlap or touch. `LARP_REFRESH_GAP=<bytes>` also joins
  ranges up to that far apart (default 0: the checks of submissions sent ahead would see a wider
  read). Exact refreshes merge only when the ranges meet (gap bytes would be copied without guards).
- The step keeps its first `Ask`; outside `LARP_ASK_WHY` it is only read by askwhy, and with
  `LARP_ASK_WHY=1` coalescing is off so every ask stays separate.
- `LARP_REFRESH_COALESCE=0` turns it off for A/B runs.
- Diagnostics: the `copies per frame` line now ends with steps submitted and refresh asks coalesced
  (with the MB they asked).

Item 4 is not done: root CBVs reach `root_view` with size 0 (`list.rs` `compute_view` /
`graphics_view`), because `crate::rootsize` carries sizes only for SRVs. The front end would have to
pass CBV sizes first.

## Evidence

The fps line in `Vodka_play.log` splits out `preparing`, the CPU work the submitting thread does
before the GPU starts. In 12-minute gameplay runs on the 7600X (build `pgo-gen-338ee20c29d5`):

| draws/frame | preparing |
|---|---|
| ~4.2k | ~5.5 ms |
| ~7.7k | ~7.9 ms |
| ~12k | ~10.1 ms |

That is roughly 3.6 ms fixed plus about 0.45 µs per draw. Copies are 0.1 ms and the GPU wait is
0.0–0.4 ms, so the per-draw part is work queued by the translators and replayed at submission.

## What happens per draw

- `draw.rs` `root_view` (~line 3330): each root constant-buffer view asks for a refresh of up to
  64 KiB (`shadow.left(address).min(1 << 16)`) and calls `shadow.refresh`.
- That ends in `HostList::defer_refresh` (`host.rs` ~13626). Its dedup key is `(shadow, address, len)`.
  Constant rings move the address every draw, so the key almost never repeats. Every draw then pushes a
  `Step::Refresh` holding an `Arc<Shadow>` clone, and the clone is an atomic increment on a cache line
  all translators share.
- Vertex buffers (`draw.rs` ~4831, `shadow.cloned()`) add one more refresh per changed slot.
- At submission the step list is walked several times: the blocked-by check (`host.rs` ~6782),
  `stale_under_flights` (~6851–6870), the write-watch ask, and the refresh copy itself.

## Proposed change

1. In `defer_refresh` / `defer_exact` and `DeferredRefreshBatch` (`host.rs` ~4761), keep a small
   per-list map from shadow pointer to the index of its latest `Step::Refresh` since the last
   `Step::Copy`/`Run`. Reset it wherever `refreshed.clear()` runs today.
2. When a new range for the same shadow overlaps or touches the existing step's range (or lies within
   a small gap, say 4 KiB), widen that step to the union instead of pushing a new one. No new `Arc`
   clone, no new step.
3. Keep the `Ask` of the widest asker, or merge asks if `Ask` supports it. Check what the write
   watch and `fed_reads` do with it.
4. Optional: root CBVs pass `size` when the engine gives it (`Ask::sized`). Use that size instead
   of 64 KiB when known, as root SRVs already do (`draw.rs` ~3390). Fewer bytes per refresh.

## How to measure first

Add a counter (under `diagnostics` or `LARP_CARD_TIMES`) for steps per submission and refresh bytes
per frame. If steps per frame are in the thousands and most ranges of one shadow are adjacent, this
is worth doing. Then A/B with `linux/fps-summary.py --min-draws 3000` and watch `preparing median`.

Any source change invalidates a PGO profile: redo `linux/build-pgo.sh gen`, collection, `merge`, `use`.
