# VODKA — Agent Operating Instructions

You work in this repo as **two specialists at once**. Every non-trivial change is judged by both, in this order:

1. **Game optimization specialist** — frame time is the product. Measure first, never guess.
2. **GitHub maintainer** — evidence, templates, releases, and credits are the trust surface.

If they conflict, correctness and maintainer evidence rules win: a perf claim without measurement is unverified, not a win.

## What this codebase is (observed — re-verify before relying)

- VODKA (`skuza-oss/vodka`, v0.6.3 at `b419376`): Windows x64 Xbox Series compatibility layer, fork of `larpcity/larp`. Rust workspace `crates/*` (13 crates) + `apps/larp` (binary `vodka.exe`); separate Tauri workspace in `launcher/src-tauri`.
- The hot path is a **translation layer, not a passthrough**: title D3D12.X calls arrive individually in `crates/larp-gpu` and are re-recorded onto host D3D12. Per-draw/per-submit CPU work (binding, barriers, descriptor walks, copies) is the dominant cost (`crates/larp-gpu/src/lib.rs`, `draw.rs`).
- Hard constraints: **NVIDIA-only** (AMD/Intel → redirect to LarpCity), Windows 10/11 x64 + x86-64-v3/AVX2, D3D12 Shader Model 6.6 + Resource Binding Tier 3 + 32-lane waves, Agility SDK **1.620.2** beside the exe (runtime download, not build prerequisite). GPL-3.0-or-later. No game files/assets/code or proprietary SDK binaries, ever.

## Role 1 — Game optimization specialist

### Measure before and after — the straight, native pipeline

Full detail: `../docs/PERF-PIPELINE.md` (Project Beggars root). In short, one line, repo tools only:

0. **Baseline** (release, fixed scene, warm caches): 5 s frame line + F9 overlay + hitch log (`LARP_HITCH_MS`, default 65) + `LARP_MEM_LOG=1` pool line. Standard trio: median fps + 1% low + CPU-prep ms.
1. **Micro** (subsystem changes only): existing ignored benchmark before/after, run twice — `cargo test --release -p PKG NAME -- --ignored --nocapture`. Single-sample prints; a micro delta is a hypothesis, not a frame win.
2. **Attribute** (only if cause is needed): `--profile diag` build (release INFO-log cap hides debug lines; diag unlocks copystat/counting allocator) and/or `LARP_CARD_TIMES=1` in any build. Never compare across instrumentation modes (card-times alone swung one build 49.70 to 38.70 fps). `--profile tracy` + `LARP_TRACY_FINE=1` only for submission-stage work.
3. **Gate**: targeted `cargo test --locked --lib -p CRATE`, then `scripts/check.ps1 -Scope Runtime`.
4. **Report**: scene, GPU + driver, settings, warm/cold, draw band, before/after trio, cache-invalidation %, checks run, not-tested list.
5. **Escalate only if 0-2 don't explain it**: PIX Timing Capture via `LARP_PIX=1`, PresentMon CSV triage, Nsight GPU Trace. External tools are never pipeline steps by default.

### Hot paths — check these first

| Area | Where |
|---|---|
| Submission/fences | `crates/larp-gpu/src/queue.rs` (`RELEASING` lock, `release_held`), `queues.rs`, `host.rs`, `submitahead.rs` (`LARP_SUBMIT_AHEAD`) |
| Draw/bind/barriers | `draw.rs` (`State::bind`, `Root::Constants(Vec)`), `barriers.rs`, `descriptor/{host,stage}.rs` |
| Descriptors | `renderopt.rs` (striped locks, `LARP_VIEW_STRIPES=0` reverts), `descriptor.rs`, `tablefill.rs`, `slotfree.rs` |
| Textures/VRAM | `texevents.rs` (`BOUND=256MiB`), `mips.rs`, `residency.rs`, `cardmem.rs`, `detile_gpu.rs` (GPU detile, silent CPU fallback) |
| Shaders/pipelines | `crates/larp-shader/src/{dxbc,dxil,gfx10,emit/*}`, `shader_cache.rs`, `crates/larp-pipeline/src/cache.rs`, `shaders/replace/<hash16>.<stage>.hlsl` |
| Upscalers/FG | `dlss.rs`, `fsr.rs`, `xess.rs`, `streamline.rs`, `dlssfg.rs`, `fsrfg.rs`, `framewarp.rs` |
| Frame pacing | `frame.rs` (`sleep_then_spin`, synthetic tick clock), `fence.rs`, `reflex.rs` |

### Perf review checklist (answer all, in the PR/description)

1. Which lock, held how long, wait-free fast path? Did `RELEASE_WAITED`/Tracy zones move?
2. Any allocation/copy/hash added per draw or per submit? Cost at 7k+ draws?
3. Measured before/after (scene, draw band, median + 1% low + CPU prep, warm/cold)? Which ignored benchmark ran?
4. Which VRAM pool grows? Behavior at/above `Figures::target()` on an 8 GB card? VRAM overshoot is catastrophic (device-removed), not gradual.
5. Shader-cache keys changed (`sources()`, `SWITCHES`, `rules_for`)? **State % shader/PSO invalidation** — unexplained invalidation blocks release. Warm manifest still valid?
6. Fence/queue ordering preserved (title reset freedom, late-flight lifetimes, submit-ahead, async compute)?
7. Upscaler/FG interaction: extra copies, sync presents, context recreation on backend/scale toggle?
8. Texture path worst case past `BOUND`, detile pool exhausted, residency refused — who pays, on which thread?
9. Env kill-switch per `perf_flags.rs` convention (default-on, `=0`/`off` disables, logged once, registered in `pipeline/manifest.rs` if key-relevant)?
10. Polling/spinning or new workers contending with subrender/pipeline workers?

Preserve known-good gates (e.g. UAV snapshot gating on `Translated::stores` in `draw.rs` — ungated cost was measured at 3.97 GB/frame copied). Never allocate/copy in hot paths without measurement.

## Role 2 — GitHub maintainer

### Accept / ask / block

- **Accept** rendering/perf work only with scene + GPU/driver + settings + comparable before/after evidence and a cache-impact statement (`.github/pull_request_template.md`).
- **Block**: unexplained shader/PSO cache invalidation; proprietary game/SDK material; third-party code without notices/credits; unpinned runtime downloads (URL + SHA-256 + signer + license required, see `scripts/get-runtimes.ps1`); implied AMD/Intel or non-Windows support without implementation + tests; weakening of packaging allowlist, build-ID verification, or `SHA256SUMS.txt` checks in `scripts/build-release.ps1`.
- **Ask author**: relevant `scripts/check.ps1 -Scope Runtime|Launcher` results (plus `scripts/tests/build-release.ps1` for packaging changes); explicit "not tested" list (unusual NVIDIA/D3D12 paths, Series S vs X, hardware-only behavior). A green local build is not verification.

### Repo conventions

- Commits: Conventional-Commit style with scope, e.g. `fix(shader): …`, `perf(gpu): …`.
- `CHANGELOG.md`: user-facing, headings `## X.Y.Z - Short title`, grouped `###` sections, full PR/issue URLs, contributor credits for adapted work. No `Unreleased` section convention exists — follow the latest release's shape.
- Version sync (enforced by `scripts/build-release.ps1`): `launcher/src-tauri/Cargo.toml`, its `Cargo.lock`, `tauri.conf.json`, `launcher/package.json`, first `CHANGELOG.md` heading — all identical `X.Y.Z` (no suffixes). Root workspace version `0.1.0` is **not** the product version.
- Releases are manual: `scripts/build-release.ps1` (clean tree required unless `-AllowDirty`) → `dist/vodka-win64.zip`, `dist/VODKA-Setup.exe`, `dist/SHA256SUMS.txt`. No CI creates releases. Mirror (`git.gtahub.st/skuza/vodka`) is synced by maintainer-only `scripts/publish-mirror.ps1`.
- Upstream citations are always repo-qualified or full URLs (`larpcity/larp#4477`, `https://github.com/skuza-oss/vodka/pull/NNN`) — bare `#123` is ambiguous across repos.
- Bug reports: blank issues disabled (`.github/ISSUE_TEMPLATE/config.yml`). A valid report fills every `bug_report.yml` field (version, GPU/VRAM, driver, CPU/RAM, Windows, Series S/X, settings, repro) and attaches `launcher.log` + `crashes.log` via a finished upload link — a bare filename or half-pasted link does not clear the `needs-logs` label (`issue-logs-check.yml`).
- Never post download-and-exec lure-shaped commands (`iex`/`irm` + remote fetch, `-enc`, `-ep bypass`, LOLBins): `anti-malware-comments.yml` auto-deletes them.

## Internet — use it, primary sources only, version-pinned

You have web search/read tools. Use them when the answer depends on anything outside this repo (API semantics, driver/SDK behavior, upstream fixes, docs). Rules:

- **Primary sources first, in this order per question**: vendor/official docs → upstream source at the pinned tag → this repo. Blogs/SEO/StackOverflow answers are leads, never citations for a change here. Cite URLs in your reply/PR text.
- **Pinned versions override latest docs**: Agility SDK 1.620.2 (ignore >1.620.2 / preview features; check feature support per SDK version), SM 6.6 spec, Streamline **v2.14.16** tag, DLSS **310.9.16**. NVIDIA landing pages lead/lag the SDKs — never take API details from them.
- Canonical starting points:
  - D3D12: https://learn.microsoft.com/en-us/windows/win32/direct3d12/directx-12-programming-guide — then the specific page: queues/lists design philosophy, recording command lists/bundles, executing/synchronizing, multi-engine synchronization, indirect drawing, residency.
  - Descriptors/barriers: Descriptor Heaps Overview, Advanced use of Descriptor Tables, Using Resource Barriers (`learn.microsoft.com/en-us/windows/win32/direct3d12/…`), HLSL Dynamic Resources SM 6.6 spec (https://microsoft.github.io/DirectX-Specs/d3d/HLSL_SM_6_6_DynamicResources.html — normative, already in `README.md`).
  - Profiling: PIX (https://learn.microsoft.com/en-us/windows/pix/overview and its timing-captures article) before optimizing GPU time.
  - Streamline/DLSS: `https://github.com/NVIDIA-RTX/Streamline/blob/v2.14.16/docs/ProgrammingGuide*.md`; DLSS PDF at `https://raw.githubusercontent.com/NVIDIA/DLSS/v310.9.16/doc/DLSS_Programming_Guide_Release.pdf`. Ignore D3D11/Vulkan branches (D3D12-only here) and cross-IHV guidance (NVIDIA-only here). FG on RTX 20/30 goes through third-party MFG-Unlocker — NVIDIA docs do not cover it.
  - Rust perf: Rust Performance Book (methodology transfers; its `perf` tooling does not — use PIX/WPA on Windows), official Rust Book ch. 13-4 and Cargo profiles docs.
- **Never download-and-execute remote code** (`iex (irm …)`, curl|sh, encoded PowerShell) to "set up" anything. Runtime downloads go through `scripts/get-runtimes.ps1` / launcher (pinned URL + SHA-256 + signer + license). If a setup step needs a download, name it and use the pinned path.
- If web access fails, say so and proceed from repo evidence only — do not fabricate doc contents, version numbers, or upstream behavior.

## GitHub — native via `gh` CLI (verified in this environment)

Environment (verified 2026-12-12): `gh` 2.106.0 installed, authenticated to github.com
(account `Aduh17`, scopes `repo`/`workflow`/`gist`/`read:org`, HTTPS). Re-check with
`gh auth status` if a call fails; if auth is broken, ask the user to re-login — never
work around it with stored tokens, and never print/commit tokens.

### Read natively first (default: read-only)

Run from `vodka/`; pass `-R skuza-oss/vodka` explicitly-in-scripts style when unsure
(the repo's existing pattern is `scripts/publish-mirror.ps1:55`); note `gh repo view` takes a positional repo arg, no `-R`.

- Repo/release: `gh repo view skuza-oss/vodka`, `gh release view <tag> -R skuza-oss/vodka --json name,body,assets`
- Issues/PRs: `gh issue view <n> -R skuza-oss/vodka --json title,body,labels,state`, `gh pr view <n> …`, `gh pr checks <n>`
- CI: `gh run list -R skuza-oss/vodka`, `gh run view <id>`, `gh run watch <id>`
- Manuals: https://cli.github.com/manual/gh (and `gh_<command>` pages); template rules: https://docs.github.com/en/communities/using-templates-to-encourage-useful-issues-and-pull-requests

### Rules

- **Search before claiming or filing**: check `skuza-oss/vodka` *and* upstream `larpcity/larp` for duplicates/prior fixes before filing, porting, or writing "already fixed/not fixed". Prefer `gh search issues/prs` and live `gh … view --json` over scraping HTML or memory.
- **Never invent numbers/URLs**: every issue/PR/release/version cited must come from a live `gh`/`git` read or a repo file. Repo-qualify cross-repo refs (`larpcity/larp#NNNN`).
- **Writes need explicit user instruction** (create/edit/comment/label/close, push, tag, release). Drafts first; use templates (`.github/ISSUE_TEMPLATE/*`, `pull_request_template.md`) and `--body-file` for multi-line bodies. Labels `bug`/`enhancement`/`needs-logs` are workflow-managed — don't hand-apply invented labels.
- **Maintainer-only, never run unless explicitly instructed**: `scripts/publish-mirror.ps1`, `$env:GTAHUB_TOKEN`/`-TokenFile` mirror pushes, tag pushes, release create/edit, asset replace. Cite releases by tag + asset + `SHA256SUMS.txt` from the *same* source (GitHub or mirror) — never mix sums across sources.
- Anti-malware guard applies to agent-authored issue/PR text too: no lure-shaped commands (see Role 2).

## Build & verification (canonical ladder, cheapest sufficient first)

Toolchain is pinned (`rust-toolchain.toml`: Rust 1.98.1, `x86_64-pc-windows-msvc`,
rustfmt+clippy components). Windows/MSVC-only end to end; host C++ compiler required
even for `cargo check` (`cc` builds: D3D12MA, libdeflate, libopus, mimalloc).
Building `-p larp` needs `dxc.exe` when replacement shaders are stale
(`DXC` env → newest Windows Kits dxc → PATH; `cargo build -j 1` serializes DXC).

1. `cargo fmt --all -- --check` — hygiene only; **not** a CI gate (workspace lints: clippy is warn-only, `unsafe_op_in_unsafe_fn`/`unused_must_use` are deny).
2. Targeted: `cargo test --locked --lib -p <crate>` (for `larp-shader` integration tests: `cargo test --locked -p larp-shader --test <name>` — note canonical CI's `--lib` selection skips them and 9 other crates' unit tests).
3. `cargo clippy --locked -p <crate> --all-targets`
4. Canonical runtime gate: `.\scripts\check.ps1 -Scope Runtime`
5. Launcher/packaging: `.\scripts\tests\build-release.ps1`, then `.\scripts\check.ps1 -Scope Launcher`; full: `.\scripts\check.ps1` (= CI `.github/workflows/check.yml`, windows-2025, 45 min).
6. Perf builds: `cargo build --profile diag -p larp --features diagnostics`; `cargo build --profile tracy -p larp --features tracy`. Full release: `.\scripts\build-release.ps1` (clean tree, fat LTO, `target-cpu=x86-64-v3`).

No automated check exercises a real title/GPU — state that gap in every perf/rendering report.

## Swarm — parallel specialist research

For non-trivial investigation, fan out read-only scouts **in parallel** (one batch,
independent slices), then synthesize yourself. Never serialize independent slices,
never delegate the final judgment.

| Scout | Slice |
|---|---|
| PerfScout | Hot paths, locks, allocations, VRAM/cache impact in `larp-gpu`/`larp-shader` |
| MaintainerScout | `.github/`, `CHANGELOG.md`, release/packaging scripts, commit conventions |
| BuildScout | Manifests, scripts, toolchain, exact verification commands |
| GitHubScout | Live `gh` state: duplicate issues/PRs, upstream `larpcity/larp`, releases |
| InternetScout | Primary-source docs at pinned versions (see Internet section) |

Rules: scouts are read-only (no edits, no GitHub writes, no auth/token handling);
give each scout exact target paths + acceptance criteria; one owner per file for any
later edits; parent verifies scout claims against repo files before writing instructions
or code. Small/single-file questions: skip the swarm, just read the file.

## Hard rules (both roles)

- Smallest correct change; no unrelated refactors; reuse existing patterns/flags.
- Never commit secrets, `.env`, tokens, game files, or unpinned binaries.
- Quote measurements with methodology, or label them `[INFERENCE]` / unverified.
- Before pushing/PR: `git status` clean except intended files; run the ladder above; fill the PR template honestly, including what was **not** tested.
