# Measuring shader preparation on Windows

The launcher uses the configured game directory, replacement shaders, GPU and profile screen effects during Full preparation. Use two release executables with the same D3D12 runtime. Keep their replacement folder, driver, screen effects, power mode and background load fixed. Run one benchmark at a time.

## Compare two builds

Run the following from the repository in a fresh PowerShell session. Adjust the executable paths to point to the two staged builds. Each should have its own matching `D3D12\D3D12Core.dll` beside it. The example reads the launcher profile and uses new temporary caches. It leaves the active caches and game storage alone.

```powershell
$config = Get-Content -Raw -LiteralPath "$env:APPDATA\app.skuza.vodka\launcher-config.json" | ConvertFrom-Json
$before = $config.paths.larpExe
$after = 'C:\staged\vodka.exe'
$env:LARP_GAME_DIR = $config.paths.gameDir
$env:LARP_DATA_DIR = $config.paths.dataDir
$env:LARP_SHADER_REPLACE = $config.paths.shaderReplace
if (!$env:LARP_SHADER_REPLACE) {
    $env:LARP_SHADER_REPLACE = Join-Path (Split-Path $before) 'shader-replace'
}
$env:LARP_LOG = 'info'
$env:NO_COLOR = '1'
$work = Join-Path $env:TEMP ("vodka-study-" + [guid]::NewGuid())
foreach ($build in 'before', 'after') {
    $exe = if ($build -eq 'before') { $before } else { $after }
    $env:LARP_CACHE_DIR = Join-Path $work $build
    New-Item -ItemType Directory -Path $env:LARP_CACHE_DIR | Out-Null
    foreach ($pass in 'empty', 'populated') {
        & $exe prepare-shaders $env:LARP_GAME_DIR --pipelines > "$work\$build-$pass.log" 2> "$work\$build-$pass.err"
        if ($LASTEXITCODE) { throw "Preparation failed. See $work" }
        Get-Content "$work\$build-$pass.log" -Tail 4
    }
}
python scripts/compare_shader_cache.py "$work\before" "$work\after"
```

The graphics driver has its own cache. Run an untimed priming pass for each executable before timing, then repeat with new temporary directories and reverse the order. Report the first driver encounter separately. Use the same mode in both builds. To isolate translation and file discovery, repeat without `--pipelines` in fresh directories.

Compare `wall_ms` from the timing line. Worker times sum work across threads and overlap with the scan. The `checks` line counts successful duplicates, accepted driver blobs and successful new creations. The launcher summary counts shaders covered, including replacements and duplicates. Check the logs for matching hardware, view limits, effects, replacements, totals, skips and failures. The Python 3.10+ comparator checks the complete multiset of VSH5 shader bodies including DXIL and binding metadata, excluding the final build-key-dependent checksum. Use it only on clean, isolated runs. It cannot establish per-container correspondence or visual equivalence.

## Recorded gameplay pipelines

For a separate startup test, copy only `created-shaders.bin`, `created-pipelines.bin` and the available `drawn-pipelines.txt` and `quad-pipelines.txt` from the launcher's pipeline cache into the `pipelines` subdirectory of a fresh test cache. Run `prepare-pipelines` with the game directory. It uses Play's queue and real pipeline descriptions, including the render-phase wait. It does not simulate loading assets, rendering frames or game memory pressure. Compare the same history and cache state each time. Check the reported creation, load and skip counts alongside elapsed time.

## Measuring Play startup

The launcher's **Full** operation checks individual shaders with placeholder partners. Play also builds combinations of stages, render state, and quad variants. To measure the queue behind the startup banner, start the actual game with the same graphics profile each time. Give each build its own cache and data folders, with the same settings file and copies of the four history files listed above. These history files describe what to compile. Omitting them changes the workload.

Measure from `host pipeline workers: started` to `startup queue drained` in the game log. This includes the normal quiet interval before the banner disappears. The timestamp of the render phase fence can depend on when the player started the game. Compare `queued`, `quad_mask_variants`, `without_a_stored_shader`, and the final `made` count. Live submissions can change the final count slightly.

For cold comparisons, isolate the driver caches too. Check for zero shader hits and no prior manifest. A fresh run can still load a blob that it just wrote for another pipeline. For warm comparisons, prime each executable in its final test location and check for zero shader misses, zero creations without blobs, and matching manifest coverage. Time several launches per build, reversing their order. Record driver versions, available memory, any throttling, failed writes, and refused blobs.

## Compute shader and pipeline comparisons

Two optional integer transformations run during compute shader translation. Bit 65536 of `LARP_SHADER_OPT` selects a single constant-buffer component when the byte address has a proven residue modulo 16. Bit 32768 removes a second sign or zero extension when the first field already has the required range. The latter requires constant folding (bit 2). To compare these passes, clear the two bits in the effective mask for the adapter, leaving its other settings intact. On the NVIDIA test setup, 32767 disables both passes and 131071 enables both. Leave the variable unset for ordinary runs so that device-specific defaults apply.

In a cold Play log, compare `made_without`, `loaded_with_blob`, `skipped_with_blob` and `shared_creations`. Each completed request belongs to one of these groups when no jobs fail. The `resident_hits` count is included in `shared_creations`. A shared job keeps its own shader bindings and uses an identical pipeline object already created on the same device. The startup index releases its references when the queue drains. The `create_without` and `create_with_blob` fields list successful driver calls by pipeline kind. These are cumulative worker times. `compute_translation_ms` is included in `translating_ms`. Wall time comes from the worker start and queue drain timestamps.

For a compute code change, compare graphics shader bodies and compute binding metadata, then validate each run's generated compute programs with the Windows SDK. Set `LARP_TEST_SHADER_CACHE` to the `shaders` subdirectory of an isolated test cache.

```powershell
python scripts/compare_shader_cache.py "$work\before" "$work\after" --compute-diff
foreach ($pass in 'before', 'after') {
    $env:LARP_TEST_SHADER_CACHE = "$work\$pass\shaders"
    cargo test --locked -p larp-gpu recorded_compute_dxil_validates -- --ignored --nocapture
}
```

The comparison checks multisets, so it cannot establish per-source correspondence. Validation checks DXIL legality. Correctness also depends on the per-operation tests and gameplay checks.

## Automatic startup workers

The initial pool is sized for the logical processors available to the process, physical RAM and free memory. Native Windows NVIDIA systems with at least 30 GiB of usable RAM and six initial workers can admit additional workers during startup. The limit follows the available CPU count. Both free physical RAM and Windows commit headroom must remain sufficient before each increase. A drop in either budget parks extra workers. The existing in-game limits remain in effect. Use `LARP_PIPELINE_RECOVERY=0` for the fixed-pool control. An explicit `LARP_PIPELINE_WORKERS` still overrides automatic sizing.

To check the optimized rule lookup against an independent decode of every shader in a local history file, set `LARP_TEST_CREATED_SHADERS` to the absolute path of an isolated `created-shaders.bin` and run `cargo test --locked -p larp-gpu decoded_rules_match_an_independent_scan -- --ignored --nocapture`.

## Profiling a full launch

Per-shader CSV tracing is compiled only with the `diagnostics` feature.
Build it with `cargo build --locked -p larp --profile diag --features diagnostics`.
Use normal release builds for final elapsed-time comparisons.

Set `LARP_PIPELINE_PROFILE` to a new directory for each diagnostic process. Run the same
Play workload to the startup queue drain. The profiler writes two CSV files.
The shader report includes time on the thread making each translation, the
final DXBC checksum, byte counts, source VGPR allocation, wave size flag,
resource count and replacement status. Translation time includes disk access.
The pipeline report records fresh driver calls, successful cached loads, shared
objects, skips, shader combinations and the original bias values. A manifest
skip before host pipeline construction has no driver call or profile row.

```powershell
python scripts/profile_pipelines.py "$work\trace" --csv "$work\ranking.csv" --top 10
python scripts/profile_pipelines.py "$work\trace" --csv "$work\details.csv" --top 10 --cache "$work\cache" --dxc "$env:DXC" --replacements "$install\shader-replace"
```

The ranking charges each entire driver call once, to its compute, vertex or
mesh input. Pixel partners can dominate the cost of a mesh combination.
Shares and cumulative percentages are within each pipeline family. Only the
top entries per family are disassembled. Missing DXBC matches stay blank.
Instruction counts come from DXC's text dump. Backward branches are an
indicator of loops, and VGPR counts refer to the console input. Neither
measures register pressure or execution time on the host GPU. Sum worker
times only for comparisons of total work. Measure elapsed time separately.

## Dynamic mesh depth bias

Vodka automatically enables dynamic depth bias for eligible depth-only mesh
passes when the device and direct command lists support it.
The title keeps its original keys and per-draw bias. Dynamic PSOs use
separate keys and preserve the remaining state. If the driver refuses
one, Vodka retries the original static stream. Quad masks and all passes
with color targets stay static. A two-target draw intermittently lost
its first bias in hardware readback tests despite reported support.

Leave `LARP_DYNAMIC_MESH_DEPTH_BIAS` unset or use `auto` for normal play.
Set it to `0` to troubleshoot with static bias. Setting it to `1` still
requires device and command-list support. The startup log reports the
result of the capability check.

The isolated hardware test uses DXC from the installed SDK and a mesh-capable
D3D12 adapter. In a fresh process it compares depth and color readback bits
after direct and indirect draws, including PSO reuse and list resets.

```powershell
Remove-Item Env:LARP_DYNAMIC_MESH_DEPTH_BIAS -ErrorAction SilentlyContinue
cargo test --locked -p larp-gpu --lib -- --ignored --exact pipeline::host::mesh_bias::hardware::dynamic_mesh_bias_matches_static_pixels --nocapture
```

For the packaged runtime on MSVC, build the test executable with the same
exports as the application. Copy this test executable into a fresh test
folder beside the installation's copied `D3D12` folder and `SDL3.dll`.
Run that executable with the same arguments after `--` above.

```powershell
cargo rustc --locked --profile test -p larp-gpu --lib --target x86_64-pc-windows-msvc -- -C link-arg=/EXPORT:D3D12SDKVersion,DATA -C link-arg=/EXPORT:D3D12SDKPath,DATA
```

Keep all game-derived files private and outside the checkout.
