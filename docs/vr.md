# VR headsets (experimental)

`LARP_VR=sbs` turns the picture into stereo for a VR headset. It's off by default and changes nothing without the variable.

The title renders one camera. VODKA makes the two eyes from that picture and its depth buffer, the way a depth-based 3D converter does. Each pixel is shifted by the parallax two eyes `LARP_VR_IPD` apart would see. Points at the virtual screen's distance (`LARP_VR_SCREEN`) have no shift; nearer ones stand in front of it and farther ones go behind. The interface planes are drawn flat into each eye. Nothing renders the scene twice, so the cost is one compute pass.

It needs DLSS or FSR answering the title's upscaler, since that's where the depth and camera come from, and frame generation off. A frame without those inputs goes out flat.

## What it does

- **The window** shows the two eyes side by side: the left eye in the left half, each squeezed to half the width.
- **The headset link** (on with `LARP_VR`): each frame is packed to 8-bit sRGB on the GPU, read back and written to a shared file, by default `Z:\dev\shm\larp-vr` (`/dev/shm/larp-vr` on Linux). A native OpenXR viewer, [`linux/vr-viewer`](../linux/vr-viewer), shows each eye in the headset and writes the head pose back to the same file.
- **Head tracking**: the head's yaw and pitch turn the title's camera through the native look hook (`larp_hle::mouselook`), 1:1 in radians. With `LARP_VR`, that hook installs even without keyboard and mouse bound.
- **Field of view**: with `LARP_VR`, every gameplay camera is widened by `LARP_VR_FOV_SCALE` at the final camera handoff (`apps/larp/src/first_person_fov.rs`). Zooms keep their ratio. In first person, `LARP_FIRST_PERSON_FOV` (now up to 150°, settable by the environment) is used instead.

## Settings

| Variable | Default | Effect |
| --- | --- | --- |
| `LARP_VR` | off | `sbs` turns stereo on. |
| `LARP_VR_IPD` | 0.064 | Distance between the eyes, in metres. |
| `LARP_VR_DEPTH` | 1 | Scales the whole stereo effect. |
| `LARP_VR_SCREEN` | 2 | Distance of the zero-shift plane, in metres. Match it to the viewer's picture distance. |
| `LARP_VR_MAX_SHIFT` | 0.04 | Largest shift, as a share of the width. Keeps the hands and weapon from tearing the picture. |
| `LARP_VR_FOV_SCALE` | 2 | Widens every gameplay camera (the tangent of half its angle times this). 1 keeps the title's angle. |
| `LARP_VR_EYE_HEIGHT` | 1080 | Height of each eye in the headset link. |
| `LARP_VR_SHM` | `Z:\dev\shm\larp-vr` | Path of the shared file. |
| `LARP_VR_LINK` | on | `0` keeps the side-by-side window without the headset link. |
| `LARP_VR_HEAD` | on | `0` turns head tracking off. |
| `LARP_FIRST_PERSON_FOV` | unset | First-person horizontal FOV at 16:9, 70 to 150. 126 is about 96° vertical. |

All of them are runtime-only for the warm pipeline manifest, so trying them doesn't throw the pipeline cache away.

## Linux with a Meta Quest (WiVRn)

1. Install [WiVRn](https://github.com/WiVRn/WiVRn) on the PC (Flatpak `io.github.wivrn.wivrn`), and the matching WiVRn app on the headset. Start the server and connect the headset.
2. Start VODKA with `LARP_VR=sbs` and with the OpenXR runtime hidden from Wine, for example `XR_RUNTIME_JSON=/nonexistent`. With a runtime visible, Proton's `wineopenxr` asks vkd3d-proton for host extensions such as `VK_KHR_external_semaphore_fd` that Wine doesn't offer, and D3D12 device creation fails. VODKA doesn't need OpenXR itself.
3. Build and start the viewer against WiVRn's runtime:

```sh
cd linux/vr-viewer && cargo build --release
XR_RUNTIME_JSON=$HOME/.local/share/flatpak/app/io.github.wivrn.wivrn/current/active/files/share/openxr/1/openxr_wivrn.json \
  target/release/vr-viewer /dev/shm/larp-vr
```

The viewer shows each eye as a picture locked to the head, 2 m away, centred in the headset's visible field. Its own settings:

| Variable | Default | Effect |
| --- | --- | --- |
| `VR_FIT` | `height` | `height` fills the headset's visible height. `width` fits the picture inside its width. `game` uses the camera's own angle 1:1. |
| `VR_SCALE` | 1 | Picture size. |
| `VR_OFFSET` | 0 | Moves the picture up (positive) or down, in degrees, on top of the automatic centring. |
| `VR_SMOOTH` | 0.06 | Time constant of the head-turn smoothing, in seconds. 0 turns it off. |
| `VR_DEADZONE` | 0.15 | Head turns smaller than this, in degrees, are ignored. |

## Limits

- 3DoF only: roll and position aren't used. The picture is locked to the head, and the camera follows it one or two frames later.
- Depth-based stereo shows small gaps behind near edges, filled from the background, and the interface sits at no depth.
- Tested on Linux (RTX 4090, GE-Proton 11, WiVRn 26.11, Quest 3). On Windows the same file and viewer protocol apply, but no Windows viewer is included.
