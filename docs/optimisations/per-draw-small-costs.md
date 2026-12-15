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

## Status

Implemented, not yet built or measured. Only the RT memo changes behaviour enough to need a switch;
the rest only changes who owns a reference.

- **`barriers.rs` `Read::texture`**: takes `host_side_ref`; the copy is cloned only when pushed to
  `copies` and the twin only when pushed to `twin_waits`/`twins`.
- **`draw.rs` `input_buffers`**: `refresh` already borrowed (it clones only when it records a
  step), so the one clone left was the `input_copies` entry. Re-recording now takes the old vertex
  entries out first (`extract_if`) and reuses an entry's `Arc` when a slot names the same copy
  again. Only a new copy is cloned, and only an old one no slot names is dropped. The index buffer
  does the same with `find_ref`.
- **`TextureSide::of` / `cast_at`**: new `descriptor::host::TextureSideRef<'a>` (borrowed copy and
  twin, from `host_side_ref`). `readable` uses it for both kept sides (`TextureSide::as_ref`) and
  sides it asks for, so a use with no kept side clones nothing. `TextureSide::of` (the staged,
  kept path) is `TextureSideRef::of(..).owned()`. `cast_at` returns `&Arc<HostTexture>` from
  `hosted_ref`.
- **`rt.rs` `heap_structures`**: the hot path took `HEAP_SLOTS` twice and MAP once and built the
  snapshot, `held` and titles. It now uses a per-thread memo (`HeapMemo`): list id (new at every
  reset), `SLOTS_EPOCH`, and a new `MAP_EPOCH` (bumped under MAP's write lock in `map()`), plus the
  handle/title pairs it read and the shown count. While list and both epochs match, a dispatch only
  asks `structure_view_at` for each remembered slot (the per-dispatch stale check the title's
  unannounced descriptor writes need) and returns: the list already keeps those generations
  (`first`/`kept_ids` dedupe). The memo is stored only when every slot showed something, so an
  unmade slot is retried at the next dispatch. `slot_owners` now also returns the epochs it read
  under its locks. `LARP_RT_HEAP_MEMO=0` takes the full pass at every dispatch, as before.
- **`walks_bound` / `walks_unbuilt` / `dropped_unbuilt`**: `first_said` checks a per-thread
  `HashSet<u64>` (hash of warning × program) first. The global mutex and string compares run only
  the first time a thread meets a program for that warning.
- **`thin.rs` `barrier_groups`**: already `SmallVec`s (`args`, `blobs`). Nothing left to do.
- **`draw.rs` root constants**: `State::root_spare` keeps up to 8 emptied `Vec<u32>`s: those of
  slots that change kind (`set`) and of every root when the state is cleared. `set_constants` takes
  one before allocating a new one.
- **`FastMap::clear()`**: left to [copy-epoch-ranges.md](copy-epoch-ranges.md).

Any source change invalidates a PGO profile.

Already done or not an issue (checked): `hosted_ref`/`host_side_ref` cover `host_resource`; draw-state
maps use the one-multiply `KeyHasher` (`descriptor/stage.rs` ~925) behind `FastMap`/`FastSet`, with
SipHash only on cold paths; pipeline and stage lookups are lock-free; per-draw counters are sharded or
behind `diagnostics`; `HostList::deferred()` is a per-list mutex, so it causes no traffic between
translators (the earlier note in `linux-cpu-tuning.md` was wrong); mimalloc is already the global
allocator (`apps/larp/src/main.rs`).
