# F10 Ocean Beach drive

Load a free-roam save in game version 1.0.2.1, then choose **F10 > Controls > City driving benchmark > Start**.
The optional ViceHook plugin moves the player to the street at the south end of Shore Dr in Ocean Beach and holds them there until the ground has loaded, spawns a Coquette on the nearest road, seats the player and lets the game's driving AI follow a fixed route north along Shore Dr through four points. Each point is snapped to its nearest road node once the car is close. Traffic and pedestrians remain under normal game control. The car and route stay fixed. Traffic can affect the lane taken and elapsed time.

After the car exceeds 1 m/s and moves two metres, Vodka records present timestamps until the car arrives within 15 metres of the destination. A completed drive writes per-frame intervals and average FPS to a new CSV in the active data directory's `benchmarks` folder. Missing road data, a refused vehicle, exiting the car or a timeout invalidate the drive.

### Building the optional plugin

In an x64 MSVC developer prompt, run `tools/city-drive/build.cmd ABSOLUTE_SDK_PATH ABSOLUTE_OUTPUT_DIRECTORY` with the [ViceHook SDK from Bogdy Menu](https://github.com/ByBogdy/bogdy-menu/tree/main/sdk/vicehook). Place the resulting `VodkaCityDrive.asi` and a compatible [ViceHook.dll for larp](https://github.com/ACDevkit/vicehook/tree/larp-support) in the runtime's `mods` directory before launching.

The two approximate Ocean Beach landmarks are from [GTA VI Landmarks Data](https://map.gtadb.org), by gtadb.org and contributors, [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). The plugin resolves nearby road positions at runtime. Native identifiers come from [GTA VI NativeDB](https://github.com/modpapi/scripthook-vi), CC BY 4.0, via the ViceHook SDK.
