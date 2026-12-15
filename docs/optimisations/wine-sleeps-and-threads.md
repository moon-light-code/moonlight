# Remaining wineserver traffic and thread churn

**Kind:** CPU (wineserver and title threads). **Effort:** trivial to small. **Risk:** low.

Background: under Wine, `std::thread::sleep` creates, sets, waits on and closes a waitable timer:
four wineserver round trips per call. That one server thread also serves the title's own
synchronisation. `larp_gpu::host::short_sleep` (`host.rs` ~15135) uses a non-alertable
`NtDelayExecution` instead.

## 1. gameinput poll and rumble threads (do this)

`larp-hle/src/modules/gameinput.rs` ~1650 and ~1659: two threads loop on
`std::thread::sleep(POLL)` (8 ms). That is 250 sleeps/s, about 1,000 wineserver requests/s, for as
long as the game runs. `larp-hle` already depends on `larp-gpu`, so the fix is to call
`larp_gpu::host::short_sleep(POLL)` there. A third sleep at ~2592 (`EMPTY_SLOT_RECHECK`) is worth
the same change if it loops.

## 2. Parallel detile under Wine (low priority)

`larp-formats/src/texture.rs` ~931–976 spawns up to 3 scoped helper threads per mip of 16 MiB or
more. Thread creation under Wine costs hundreds of µs. On a CPU that is already saturated, the
helpers add no throughput. Option: `wanted = 1` under Wine, or a persistent pool. The Wine check is
`larp_gpu::host::on_wine` (`host.rs` ~15153). `larp-formats` does not depend on `larp-gpu`, so pass
the answer in, or give `larp-formats` its own check.

## 3. XTaskQueue delayed callbacks (not worth it here)

`xasync.rs` ~536 still spawns one thread per `XTaskQueueSubmitDelayedCallback`. The diagnostic that
logs at 64, 128, ... calls (commit "diag(xasync)") never fired in three 12-minute gameplay runs, so
this title makes fewer than 64 such calls per run. Leave it.

## Already fine (checked)

Translators block on a `Condvar` (`thin.rs` ~1390). Hot waits use bounded spin, then yield, then
sleep (`watch.rs` ~1173, `heapfeed.rs` ~1964). The SDL 1 ms tick (`sdl.rs` ~479) only runs when
SDL3 is loaded, which it isn't in this setup.
