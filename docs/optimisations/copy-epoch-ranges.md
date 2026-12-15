# Invalidate per-list caches by range, not on every title copy

**Kind:** CPU (translators) and driver CPU (vkd3d-proton). **Expected gain:** medium to high if title
copies interleave with draws. **Effort:** medium. **Risk:** medium (cache correctness).

## Status

Items 1 and 2 are implemented in `host.rs` but not built or measured yet:

- `Deferred::asked` is a sorted, joined set of the title ranges (`[from, to)`) of every refresh that
  `refreshed` took. `join_range` adds to it, with no search for a range at or after the last one,
  and `refreshes_end` empties it. Title addresses are compared, not per-copy offsets, so two host
  copies over the same title memory are both covered.
- `HostList::defer_copy` calls `Deferred::copy_pushed`. That ends `refreshed` and bumps
  `refresh_epoch` only when the copy's destination overlaps `asked` (`touches`; touching is not
  overlapping). `latest` is cleared at every copy anyway. Otherwise a refresh asked after the copy
  could widen a step that runs before it and read the old bytes.
- Fills (`HostList::defer_fill`) add their title source range to `asked` too: `draw.rs` keeps the
  filled upload memory on the epoch (`cbv_gpu_cache`, `fed_srv_pad_cache`), so a copy over the bytes
  a fill read must move it, or a later draw binds the pre-copy snapshot. (Found in review before the
  first build; the first draft recorded only refreshes.)
- `defer` (`Step::Run`, arbitrary work) still ends everything unconditionally.
- `LARP_COPY_EPOCH_RANGES=0` restores the old behaviour (an epoch per copy) for A/B runs.
- Diagnostics: the `copies per frame` line now ends with the recorded title copies that ended a
  list's refreshes and those that left them standing.

Item 3 (vertex-buffer diff per slot) was done separately in `draw.rs` (`State::host_vertex`, see
[gpu-and-driver.md](gpu-and-driver.md)).

The invariant behind `refresh_key` is unchanged: while the key stands, every refresh the list
asked is in `refreshed`, and none of them ran before a copy that wrote its bytes.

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
