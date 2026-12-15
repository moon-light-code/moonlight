# GPU and driver (vkd3d-proton) side

On the measured rig the GPU is not the limit: the fps lines show 0.0–0.4 ms per frame waiting on the
GPU, and the RX 7900 XT runs well below full load. What costs is **driver CPU time**: every D3D12
call is translated by vkd3d-proton on the same saturated CPU. The goal is fewer and cheaper API
calls, not GPU work.

## Opportunities

1. **Vertex-buffer rebinding.** After every epoch bump (see [copy-epoch-ranges.md](copy-epoch-ranges.md))
   `draw.rs` ~4817–4846 sets all vertex buffers from slot 0 in one `IASetVertexBuffers`. Diff per slot
   and set only the changed run. vkd3d turns each call into `vkCmdBindVertexBuffers2`, and a smaller
   range is cheaper.
   *Implemented:* `State::host_vertex` records the views set on the current host list (by
   `HostList::id`); `input_buffers` sets only the run of slots that differ, and nothing when a cache
   drop finds the same copies again. It is forgotten on list reset, `tables_done`, foreign commands
   (`mark_replay_needed`) and CPU rectangle expansion, which binds slots of its own. Not yet measured.
   `LARP_VERTEX_DIFF=0` sets every slot from 0 at each recording, as before.
2. **Descriptor re-creation after cache drops.** The table-slot cache is keyed on the epoch, so each bump
   re-creates descriptors (`host.make_held` / `raw_at`). Each is a vkd3d descriptor write (and, with
   descriptor buffers, a memcpy plus bookkeeping). Range invalidation removes most of these.
3. **vkd3d-proton settings to A/B (no code):** `VKD3D_CONFIG=no_upload_hvv` (if the upload heap ends up
   in host-visible VRAM and CPU writes to it are slow) and `VKD3D_CONFIG=force_host_cached`. Check
   `pipeline_library_app_cache`, already on. One variable at a time, with the standard request.
4. **RADV:** `RADV_PERFTEST=` options have little CPU effect. GPU-side work is not the limit here.

## Already in good shape (checked)

- Barriers: the read set is reused per thread (`barriers.rs` ~1819); global barriers are deduplicated,
  merged and pruned (~1001–1030); batches coalesce across calls (~1700, ~1745).
- Root arguments: `Sent` skips repeated root views, tables and constants and sends only changed
  constant spans (`draw.rs` ~3530–3600). Heaps and root signatures are set only on change (~4966–5005),
  and root signatures are shared by layout.
- ExecuteIndirect is used only for the title's own indirect draws (about 2 per frame). Bundles are not
  used and would not help under vkd3d, which records bundles as ordinary commands.
