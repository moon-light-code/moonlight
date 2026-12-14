# Optional RADV facial animation shader

Try this only for frozen lips or jaws stuck open during dialogue, as reported in [#1107](https://github.com/skuza-oss/vodka/issues/1107). This experiment changes one compute shader, `CS_FormulaOperation`. It keeps the first 4,096 words of temporary animation data in thread-group memory between evaluation rounds. The separate crash in that report remains unexplained.

[PR #1192](https://github.com/skuza-oss/vodka/pull/1192) reports corrected faces on an RX 7900 GRE and [an RX 9070 XT](https://github.com/skuza-oss/vodka/pull/1192#issuecomment-7672845303) running v0.7.0. Results on the RX 6700 XT in #1107 are unconfirmed.

## Before trying it

The normal build skips this folder. The optional shader has **no automatic hardware check**. Use only a working Linux portable installation with Mesa RADV and vkd3d-proton under Proton or Wine. Check the original run on the same adapter first.

- Confirm RADV with `vulkaninfo --summary` and the selected Radeon adapter (`vendor=0x1002`) in VODKA's log.
- Look for `host device: wave lanes` with `max=64` and `host view heaps: hold 1000000 views`. Stop if either is missing or different. A wider heap puts the shader's reserved descriptors in different slots.
- Have the [Linux setup](../../../linux/README.md) working and the Linux DirectX Shader Compiler (`dxc`, or its path in `DXC`) available. Close VODKA first.

## Make a separate copy

From the source checkout root in Bash, set `stock` to a separate, clean portable installation containing `vodka.exe`. The Linux wrapper sets `LARP_SHADER_REPLACE` itself. Copy the full package so the wrapper finds all matching shaders and sidecars. The final hard link installs only the new shader and fails if the destination already exists.

```bash
stock="/absolute/path/to/vodka-win64"
(
    set -euo pipefail
    stock=$(realpath -e -- "$stock")
    [[ -f "$stock/vodka.exe" && -f "$stock/linux/run.sh" &&
       -d "$stock/shader-replace" && ! -L "$stock/shader-replace" ]]
    trial=$(mktemp -d -- "$HOME/vodka-radv-face.XXXXXXXX")
    printf 'Trial directory: %s\n' "$trial"
    [[ "$trial/" != "$stock/"* ]]
    cp -a -- "$stock" "$trial/portable"
    folder="$trial/portable/shader-replace"
    hash=0aa7934094794dbf
    shopt -s nullglob nocaseglob
    existing=("$folder"/0aa7934094794dbf.*)
    if (( ${#existing[@]} )); then
        echo "This copy already contains files for $hash. Stop here." >&2
        exit 1
    fi
    "${DXC:-dxc}" -nologo -T cs_6_6 -E main -HV 2021 -O3 -Qstrip_reflect \
        -DLARP_VIEW_HEAP_SIZE=1000000u -I shaders/replace \
        "shaders/optional/radv-face/$hash.compute.hlsl" -Fo "$trial/$hash.compute.dxil"
    ln -T -- "$trial/$hash.compute.dxil" "$folder/$hash.compute.dxil"
)
```

Continue only if the commands succeeded. Use the printed directory below. The new data directory starts without your settings or saves. The new cache takes time and disk space to populate. The wrapper still uses your configured Wine or Proton prefix.

```bash
trial="/absolute/path/to/the/printed/trial/directory"
LARP_LINUX_DATA="$trial/data" LARP_LINUX_CACHE="$trial/cache" \
    bash "$trial/portable/linux/run.sh" "/absolute/path/to/game"
```

Compare the same dialogue with the same console profile and graphics settings. Look for `shader replaced` with `hash="0aa7934094794dbf" stage="compute"` in the terminal. The expected interface has eight user-data dwords at `b0`, a table at dword 4, the group base (`Other(260)`) at dword 5, and raw SRV `t252` in space 1. Stop if the interface differs or the shader is refused. A successful load alone does not confirm that animation improved.

To revert, close the trial and use your original installation as before. No files need to be removed.

## Credits and license

[iws322112 wrote the shader for larpcity/larp](https://github.com/larpcity/larp/commit/44b6a8dd4f5fefa45e09b46b59cd9b20d0b4fa31). [m0rsec ported it to VODKA](https://github.com/m0rsec/vodka-amd/commit/7ffd0f2b319acbe945e9234d8d9cf3e948c550af) and tested it on the RX 7900 GRE. The port credits iws322112 and Claude Opus 5.5 as co-authors. The unchanged HLSL uses the repository's [descriptor layout](../../replace/view_heap_layout.hlsli) and retains the [upstream GPL-3.0-or-later license](https://github.com/larpcity/larp/blob/44b6a8dd4f5fefa45e09b46b59cd9b20d0b4fa31/Cargo.toml). See [LICENSE](../../../LICENSE).
