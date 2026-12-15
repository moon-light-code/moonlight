# Disabled replacements

These hand-written mesh shaders shipped in v0.4.6–v0.4.8 and were retired in v0.4.9 after vertex
explosions on palms, plants and ground cover (issue #16). Corrected experimental copies are now in
`../replace/`, but the runtime still uses translated shaders unless `LARP_NATIVE_FOLIAGE=1` is set.
Do not make the option default-on until the packed gas-station foliage scene is visually verified.

- `adc5c689b0552cc2` rigid prop foliage, `89a622617919c92a` skinned prop foliage (both use `foliage_mesh_common.hlsli`)
- `a6a6702e5c2a8ba9` ground cover
- `b7a81f5b96f4ca93` PBR meshlet shader (removed with the others in the user test that cleared the bug; not shown to be faulty)

The corrected copies select meshlets separately for vertex and primitive lanes, use packed capacities
(`packV`/`packP`) for output strides, and emit degenerate padding when a meshlet's actual counts are
below those capacities. This addresses the statically identified packed-group mismatch, but remains
a candidate until compared against the translated shader with `LARP_SHADER_SAVE` at the gas-station
plants scene and checked for vertex explosions, missing foliage and shadow changes.
