# Local dialogue replacements

VODKA can play a local voice package with either Opus backend. Playback is off by default. A package contains a catalogue of packet fingerprints and replacement recordings supplied by its author. The game archives stay unchanged.

## Use a package

1. Extract a trusted package to a dedicated folder outside the source checkout. Find the folder containing `current.json`. Read-only access is enough for playback.
2. From the extracted VODKA release folder, set the path in PowerShell before starting the game. For a package in a sibling folder named `dialogue`, use the following command.

   ```powershell
   $env:LARP_VOICE_DIR = (Resolve-Path -LiteralPath '..\dialogue').Path
   ```

3. Run your usual [VODKA command](../README.md#command-line) in that shell. Existing Voice Studio launchers can keep setting `VICTORY_VOICE_DIR`. The `LARP_VOICE_DIR` setting takes precedence.
4. To disable replacement, close the game, clear both variables in the launching environment and start again.

   ```powershell
   Remove-Item Env:LARP_VOICE_DIR, Env:VICTORY_VOICE_DIR -ErrorAction SilentlyContinue
   ```

The package reader uses local files only. No plugin, editor or network service is required. Choose a trusted directory and keep it under your control. An invalid initial catalogue produces a warning and leaves the original audio available.

Use ordinary local files and directories inside the pack. The reader refuses symbolic links, Windows junctions and other reparse points, including cloud placeholders. If a cloud provider keeps reparse points on downloaded files, copy the pack outside the sync folder. Descriptors, indexes and journals must have a single hard link. Voice Studio can share immutable WAVs between editions using hard links. VODKA reads those WAVs only after checking the handle and accepts the samples only after checking their size, full BLAKE3 digest and audio format. The reader does not sandbox a hostile publisher or prevent changes to the trusted root.

## What plays

The decoder continues to process the original Opus packets. A unique match selects the replacement before the title trims frames or splits channels. Ordinary lines need a matching prefix. Scene tracks also support entry at distinctive packets partway through a line. Shared silence, ambiguous transitions and trailing padding are poor evidence for starting a new line.

In an identified ordinary line, the title can omit copies of the 20 ms Opus silence packet. After two matching copies the decoder can skip up to 400 ms of the same silence if the next distinct packet matches exactly. If the decoder resets during that pause, a previously played replacement can resume once in the same edition. A unique packet just after the pause must be within 400 ms of the last played position and the next packet must confirm it. Silence alone cannot start a replacement.

With diagnostics enabled, `skipped_frames` counts omitted source frames on a continuing decoder. A new decoder reports its own start position. A disk miss has a separate `last_stream_miss_frame` field.

The streaming index keeps up to 80 ms of each recording in memory. A background worker fetches and verifies the rest. The full-recording cache is limited to 128 MiB per loaded edition. Packet tables, resident intros and any pinned previous editions use additional memory.

When a seek starts beyond a resident intro, the first packet can play in the original language while the worker fetches the recording. The following packet must confirm the position. If the recording is still unavailable when needed, the decoder keeps the original for the rest of that continuous line. An update takes effect on a subsequent line.

### Start a seek with the replacement

For a pack that fits in memory, set a PCM budget before launch. This example allows up to 2 GiB of decoded recordings per edition.

```powershell
$env:LARP_VOICE_PRELOAD_MIB = '2048'
```

VODKA verifies and loads all takes before making the edition available. A recognized, unambiguous scene seek can then use the replacement from its first packet. Startup and updates take longer. If a streamed pack exceeds the budget, the entire pack stays in streaming mode. A bad WAV or mismatched intro rejects the requested preload. The previous edition stays active on a failed update.

The setting accepts 0 through 2048 MiB. Zero or unset keeps normal streaming behavior, including the existing 128 MiB threshold for small editable v1 packs. The budget applies to PCM **per edition**. A new edition can coexist with two older editions while lines finish. At 2048 MiB that can mean **6 GiB of PCM**, plus indexes, intros and temporary buffers. Unchanged recordings can share memory. Publication waits when both retired slots are in use.

Initial preload delays startup while VODKA reads and verifies the WAVs. A live update performs that work on the publisher thread. Existing playback continues using the previous edition during verification. Leave preloading off for frequent edits or when memory is tight.

## Package layout

| Path | Purpose |
| --- | --- |
| `current.json` | Selects the published catalogue. A v2 descriptor contains `version` set to 2 and `index` set to the lowercase BLAKE3 digest of the binary index. |
| `indices/<digest>.bin` | Streaming index with the `VODKAV02` header, packet fingerprints and PCM intros. |
| `takes/<digest>.wav` | Canonical 48 kHz mono PCM16 WAV. The digest covers the entire file including its 44-byte header. |
| `global-v1.bin` | Optional recognition index for logging missing lines. Its matches cannot select a recording. |

Write immutable WAVs and the index first, then atomically replace `current.json`. Keep old files available while playback may still refer to them. The file watcher checks for changes every half second. It keeps the previous edition if a new catalogue fails validation. Removing the descriptor clears replacements on the next refresh.

For authors, the [v2 reader](../crates/larp-hle/src/modules/apu/voice/binary.rs) and [synthetic package builder](../crates/larp-hle/src/modules/apu/voice/binary/tests.rs) describe the binary layout. The reader also supports editable v1 catalogues. Each entry contains an ID, a frame count, a pre-skip, ordered packet hashes and durations, and an optional take digest. An optional `stream.json` snapshot is used only when its source digest matches the editable catalogue.

## Collect missing lines

With `LARP_VOICE_DIR`, VODKA reads the pack without writing to it by default. To collect missing lines, use a writable copy and set `$env:LARP_VOICE_LOGS = '1'` before launch. Existing Voice Studio sessions using only `VICTORY_VOICE_DIR` keep logging by default. Set `$env:LARP_VOICE_LOGS = '0'` to disable logging in either mode.

VODKA updates `last.json` and keeps the current and previous segments of both `playback.jsonl` and `missing.jsonl`. Each segment holds up to 2 MiB. Copy the logs elsewhere before the next rotation if you need a longer history. Existing `missing-archive` folders stay untouched. Keep logs local when sharing a pack. Playback counters measure decoded frames before the game's mixer.

## Verify without the game

Run the synthetic tests in the source checkout on Windows.

```powershell
cargo test --locked -p larp-hle --lib modules::apu
```

These tests generate their own packets and WAVs. They exercise both decoders, concurrent dialogue, hot reload, fallback, malformed inputs, preload limits and cache eviction. To check a local v2 index without starting playback, run the following in a shell with `LARP_VOICE_DIR` set.

```powershell
$env:VICTORY_REVIEW_LIVE = $env:LARP_VOICE_DIR
cargo test --locked -p larp-hle --lib validate_published_audio -- --ignored --nocapture
```

The recorded seek checks require local fixtures outside the checkout. Point `VICTORY_VOICE_TRACE` at a directory containing `trace/<line-id>/0.opus`, `1.opus` and so on, with one mono 20 ms packet per file. Use a matching v2 edition with seekable scene tracks, at least 64 clips of 140 ms or longer and up to 2048 MiB of PCM. Use a separate trace of unrelated speech for `recorded_unregistered_neighbors`. No recordings are distributed here.

```powershell
$env:VICTORY_REVIEW_STREAM = $env:VICTORY_REVIEW_LIVE
$env:LARP_VOICE_PRELOAD_MIB = '2048'
cargo test --locked -p larp-hle --lib -- --ignored --nocapture --test-threads=1 recorded_cold_midpoint_then_cached_replay recorded_preloaded_midpoint_both_codecs stream_replay_overlapping_lines
Remove-Item Env:LARP_VOICE_PRELOAD_MIB
# Switch VICTORY_VOICE_TRACE to the unrelated speech before this command.
cargo test --locked -p larp-hle --lib recorded_unregistered_neighbors -- --ignored --nocapture
```

## Credits

Adapted from VIctory and Voice Studio by Inuzhon and the VIctory contributors, based on VIctory revision `42b1a37bf7b20ce8ba94343d87dc2b48ebf150fc` and subsequent local streaming work, under GPL-3.0-or-later. This integration uses VODKA's existing XApu queue, decoder pool and output layout.
