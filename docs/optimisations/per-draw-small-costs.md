# Small per-draw and per-dispatch costs

**Kind:** CPU (translators). **Effort:** small each. **Risk:** low. Gains are individually small;
together they trim shared-cache-line traffic between the 4 translators.

| Where | Today | Change |
|---|---|---|
| `barriers.rs` ~1141 `texture()` | `resource::host_side` clones two `Arc`s per texture barrier entry, even when the entry is already in `copies` and the clone is dropped | Use `host_side_ref` (`resource.rs` ~2186) and clone only on push |
| `draw.rs` ~4831 vertex buffers | `shadow.cloned()` per changed slot | Borrow, and let `refresh` clone only when it records a new step (see [refresh-coalescing.md](refresh-coalescing.md)) |
| `descriptor/host.rs` ~4636 `TextureSide::of`, `resource.rs` ~1453 `cast_at` | clone `Arc`s for views that are neither staged nor kept | Borrow as `hosted_ref` does |
| `rt.rs` ~2872 `heap_structures` | per ray-tracing dispatch: the global `HEAP_SLOTS` mutex taken 4 times, 4 `Vec`s built, every slot walked | Memoise per list and heap-slot generation |
| `rt.rs` ~2955 `walks_bound`, ~2982 `walks_unbuilt` | global mutex and linear string compares on every bind | A per-shader "already reported" flag, or a hash set of hashes |
| `thin.rs` ~2074–2101 `barrier_groups` | 3 `Vec`s per call on the title thread | `SmallVec` or reused scratch |
| `draw.rs` ~4250 | `Root::Constants(Vec::new())` when a root slot changes kind | Reuse the buffer |
| `FastMap::clear()` on epoch change | O(capacity) | Becomes rare with [copy-epoch-ranges.md](copy-epoch-ranges.md) |

Already done or not an issue (checked): `hosted_ref`/`host_side_ref` cover `host_resource`; draw-state
maps use the one-multiply `KeyHasher` (`descriptor/stage.rs` ~925) behind `FastMap`/`FastSet`, with
SipHash only on cold paths; pipeline and stage lookups are lock-free; per-draw counters are sharded or
behind `diagnostics`; `HostList::deferred()` is a per-list mutex, so it causes no traffic between
translators (the earlier note in `linux-cpu-tuning.md` was wrong); mimalloc is already the global
allocator (`apps/larp/src/main.rs`).
