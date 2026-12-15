# DualSense feedback over USB on Windows

For the full feedback path, connect **one DualSense or DualSense Edge** with a USB data cable. Select **Native input** under **Settings → Controller → PlayStation input** for the most direct comparison. Enable the adaptive triggers and USB haptics. Input and audio are separate devices, so working buttons alone cannot confirm feedback.

## Check the Windows output

Keep your normal speakers or headphones as the default output for media and game sound. Leave the controller's playback device enabled, unmuted and above zero. The USB endpoint carries pad sounds on channels 1 and 2 and the two actuators on 3 and 4. The launcher expects four channels at 48 kHz for its tests. A communications-only default is fine.

If Windows moves all sound to the controller, switch the main output back, then select **Recheck**. After a hot swap, give Windows time to enumerate audio. If only buttons and triggers work, try reconnecting the cable. The launcher reports the issue without changing the system volume or the selected device.

## Check what you can feel

1. Stop the game and open **Controller feedback test** with the mouse. Keep the window focused. On an Edge, use full trigger travel.
2. Follow the blue trigger. Squeeze L2 past 35%, hold for about a second and release after the pulse. Check that resistance clears. Repeat on R2.
3. Hold both grips. Each side should give two clean taps while the other stays quiet.
4. Listen for one short sound below the touchpad. The speaker test pauses if Windows is sending the main output to the controller.
5. Confirm what you felt or heard. A completed hardware write cannot answer this question. The summary can repeat a failed check.

Inside the dialog, use Left/Right to change checks, Up/Down to adjust the current level, Cross to confirm and Circle to stop or close. Losing focus stops a running check. The guide requires one wired controller and clears answers when the controller changes.

## In game

Levels in the launcher apply to the next game launch. The launcher keeps saved selections. Missing settings, including those in older profiles, use **Original** for the grips (the same +8 dB as v0.7.3) and **Strong** for the speaker (+5 dB). Select **Original** for the speaker to use the runtime's 0 dB gain. The test uses bounded diagnostic signals so it can be repeated without loading a save.

| Level | Grip gain | Speaker gain |
| --- | ---: | ---: |
| Gentle | +6 dB | −6 dB |
| Original | +8 dB | 0 dB |
| Boost | +14 dB | +3 dB |
| Strong | +16 dB | +5 dB |
| Extra strong | +20 dB | +9 dB |

The grip gain applies to authored haptics. Above Strong, motor-only effects and menu taps get up to another 4 dB without extending the tap. The speaker has a separate stereo limiter at high gain. Trigger force is a separate control.

To compare in game, scroll a menu one item at a time, drive over a curb, then call a contact. The log reports both gains on startup. A four-channel endpoint and a successful native output selection are needed for pad sound. Without a confirmed route the sound stays on the main mix. Set the in-game vibration strength above zero to feel the grips.

Bluetooth keeps normal HID rumble by default. To try experimental Bluetooth haptics, set `LARP_DS_BT_HAPTICS=1`. Use USB for the speaker and the guided tests. Bluetooth has not had equivalent hardware coverage.

### Environment overrides

On Windows the launcher owns `LARP_HAPTICS_GAIN_DB` and `LARP_DS_SPEAKER_GAIN_DB`. It clears inherited values and sets each gain for Play only when the selected level differs from Original and USB haptics are enabled.

The following runtime options pass through from the parent environment. They have no launcher controls. None of these options or the two gains changes the shader cache key.

- `LARP_DS_SPEAKER` and `LARP_DS_POLICE_RADIO` control sound routing.
- `LARP_DS_RUMBLE_V1`, `LARP_DS_BT_HAPTICS` and `LARP_HAPTICS_RUMBLE_MIX` control legacy rumble, experimental Bluetooth output and motor mixing.
- `LARP_HAPTICS_LOG` and `LARP_HAPTICS_LEVEL_DB` control diagnostics.

## Credits

Thanks to the authors of the following LARP changes. These are the revisions used by the local integration, which may differ from the current PR heads. The four LARP revisions and the VODKA #518 revision below declare `GPL-3.0-or-later` in their workspace manifests and carry the same root [LICENSE](../LICENSE) as VODKA v0.7.3.

| Source | Contribution adapted here |
| --- | --- |
| [scratchyone, #1909](https://github.com/larpcity/larp/pull/1909) · [`9cdd243`](https://github.com/larpcity/larp/tree/9cdd243455c97aa740c908373fb3a633f5984148) | USB output mode and motor mixing |
| [a-elkaim, #3116](https://github.com/larpcity/larp/pull/3116) · [`d3a871f`](https://github.com/larpcity/larp/tree/d3a871fa9673441b08178f0b1018b9c821f43d5a) | Controller sounds, headset routing, radio and DualSense behavior |
| [RomanFama592, #3351](https://github.com/larpcity/larp/pull/3351) · [`bb50664`](https://github.com/larpcity/larp/tree/bb50664cec7ec0955644798c6acf1d78dd4275d0) | Optional Bluetooth haptic transport |
| [hlriffel, #3102](https://github.com/larpcity/larp/pull/3102) · [`088add1`](https://github.com/larpcity/larp/tree/088add15964292a6766eabb0e12d955c223728db) | Full trigger input at 95% travel |

Thanks to [swad231, VODKA #518](https://github.com/skuza-oss/vodka/pull/518) for the surround fold adapted from [`55252b6`](https://github.com/skuza-oss/vodka/tree/55252b6adc60faa5e4ca71133f30d7ce0fac4034), independent speaker routing and the cache-key observation. [SwimmingTiger, #1002](https://github.com/skuza-oss/vodka/pull/1002) provided a useful independent comparison of HID behavior and gain. [106399353](https://github.com/skuza-oss/vodka/issues/1892) documented the jack routing problem and [surround case](https://github.com/skuza-oss/vodka/issues/1086).

Thanks also to [Mert Bak and the original touchpad contributors](https://github.com/larpcity/larp/pull/2490), to cparedes and qweeren for the speaker routing notes credited in LARP #3116, and to k-qno1 for [VIctory-xmem #273](https://github.com/lobomfz/VIctory-xmem/pull/273), the basis of the USB mixer. The menu handling builds on [VODKA #1705](https://github.com/skuza-oss/vodka/pull/1705).
