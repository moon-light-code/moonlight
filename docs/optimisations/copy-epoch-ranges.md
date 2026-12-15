# Invalidate per-list caches by range, not on every title copy

**Kind:** CPU (translators) and driver CPU (vkd3d-proton). **Expected gain:** medium to high if title
copies interleave with draws. **Effort:** medium. **Risk:** medium (cache correctness).

## What happens today

`HostList::defer_copy` (`host.rs` ~13380) and `defer` (~14243) run for every title
`CopyBufferRegion`/`CopyResource` that is deferred (`list.rs` ~1293, ~1343). Each one:

- clears `deferred.refreshed` (every later draw asks its refreshes again), and
- bumps `refresh_epoch`.

A comment there records 14,042 such copies per frame in one run (about 480 bytes each).

The epoch is part of the keys that:

- clear the `Seen` sets (`draw.rs` ~2307–2315),
- drop the SRV/CBV/table-slot caches (`draw.rs` ~7271–7300, `prepare_table_srv_cache`). Descriptors
  are then made again (`host.make_held` / `raw_at`, ~8166), and each one is a vkd3d descriptor write.
- rebind every vertex buffer from slot 0 with one `IASetVertexBuffers` (`draw.rs` ~4791–4846).

So a frame with copies between draws loses most of the per-list caching it was built for.

## Proposed change

1. Keep a per-list record of the ranges refreshed since the last epoch: a sorted interval set, or a
   coarse page bitmap keyed by shadow.
2. In `defer_copy`, bump the epoch and clear `refreshed` only when the copy's destination overlaps a
   recorded range. A copy into memory no draw of this list has read yet cannot make a cached
   refresh or view stale.
3. Independently, diff vertex-buffer views per slot and call `IASetVertexBuffers` only for the
   changed run of slots.

## How to measure first

Count, per frame: deferred copies, epoch bumps, table-slot cache rebuilds and `IASetVertexBuffers`
calls. If epoch bumps are close to the copy count and copies sit between draws, go ahead. Verify
correctness with a capture/replay pair (`--features replay`) and a visual check of a busy scene
(driving), since stale caches show up as flicker or wrong textures.
