# truekeys

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/img/banner-dark.gif">
    <img alt="The keyboard and mouse layout changing with the player's state: on foot, aiming, weapon wheel, car, radio menu, aircraft, parachute, menus" src="docs/img/banner-light.gif" width="100%">
  </picture>
</p>

<p align="center">
  <a href="https://fivenine.github.io/truekeys/"><img src="docs/img/open-map.svg" alt="Open the interactive control map" height="56"></a>
</p>

Native keyboard & mouse controls for one console build of a game that PC hosts can run.

## Install

1. Download from [Releases](https://github.com/FiveNine/truekeys/releases):
   - **Windows:** `truekeys-<version>-windows.zip`. **Extract all of it** to a folder (right-click →
     *Extract All…*): the installer needs `truekeys.dll` next to it, and running it from inside the
     zip doesn't bring that along.
   - **Linux:** `truekeys-installer` (one file; make it executable first: right-click → Properties →
     *Allow executing*, or `chmod +x truekeys-installer`).
2. Run the installer, press **Browse…** and pick the game folder (the one with the game's `.exe`). It checks
   that the game is the [supported build](#supported-build).
3. Press **Install**.
4. Start the game with your host the way you always do. truekeys is on for the whole session; to play
   without it, uninstall it (or start the game without it).

To update, run a newer installer and press **Update**: your `truekeys.ini` gets the new default
bindings and keeps every line you changed, added or removed (the old file stays as
`truekeys.ini.before-<n>`). **Uninstall** puts the game's files back as they were and removes
every file truekeys made: the icon library, `truekeys.ini` and its backups, and the logs. Copy
`truekeys.ini` somewhere else first if you want to keep your bindings.

What it does in the game folder:

- `amd_fidelityfx_loader_xbox.dll`: the game's FidelityFX loader is kept as
  `amd_fidelityfx_loader_xbox_original.dll` and truekeys takes its place. Hosts load the DLLs a
  game ships beside its exe, so truekeys starts with the game; every call to the loader goes on to
  the original, so the game's upscaler works as before.
- `input_icons_truekeys.gfx`: the keycap icons for button prompts.
- `truekeys.ini`: your bindings (new, or upgraded as above).

Without a window: `truekeys-installer --install <game folder>` (also `--uninstall`, `--status`).

### PengVIn

[PengVIn](https://github.com/lobomfz/PengVIn) runs the game on Linux without Wine. The Linux
installer sets truekeys up for it when you tick **I use PengVIn** (without a window:
`--install <game folder> --pengvin`). It is off unless you pick it, and an update keeps your choice;
untick it (`--no-pengvin`) to take it out again. That adds two things, and **Uninstall** takes both
back:

- `vcruntime140_1.dll` in the game folder: a second copy of truekeys, with the game's own file kept
  as `vcruntime140_1_original.dll`. PengVIn serves the FidelityFX loader itself while its FSR 4 is
  on and never loads the file; this one it always loads. On other hosts it only passes calls on.
- `keyboard_mouse = false` under `[input]` and `key_prompts = false` under `[dev.rico]` in
  `~/.config/PengVIn/config.toml`. PengVIn's own keyboard and mouse mode changes the same places in
  the game's code, so only one of the two can be on. If it is on, truekeys stays off and says so in
  `truekeys.log`. With another settings file (`--config`) or a profile that switches it on, set the
  two lines there yourself.

PengVIn sends no window messages, so truekeys reads the mouse from the display server (Wayland, or
X11). PengVIn keeps the pointer hidden and locked to the window, so menus and the map show no
arrow: the item under truekeys' own pointer lights up as you move. PengVIn's keys for letting go of
the mouse, F2 and the key left of 1, still work.

### VODKA

[VODKA](https://github.com/skuza-oss/vodka) has a keyboard and mouse mode of its own (a pretend
controller from your keys, mouse look, its own key prompts). It changes the same places in the game
as truekeys, so the two fight. Tick **I use VODKA** in the installer (without a window:
`--install <game folder> --vodka`) to switch VODKA's mode off. It is off unless you pick it, and
an update keeps your choice; untick it (`--no-vodka`) to take it out again. That does two things,
and **Uninstall** takes both back:

- `Enabled = 0` in `bindings.ini` in the game folder, which is where VODKA keeps its bindings. Only
  that one line changes, with a comment holding the line that was there.
- `vodka = on` in `truekeys.ini`. With it, truekeys checks the bindings file VODKA really uses each
  time the game starts (VODKA's launcher passes it to the game). If you picked another bindings file
  in VODKA's launcher, or switched VODKA's mode back on in its menu, truekeys switches it off there
  and shows a note in the game asking you to restart once.

Your keys stay in `truekeys.ini`. Don't point VODKA's bindings file setting at `truekeys.ini`: the
two files look alike but mean different things, and VODKA stops with an error such as
`bindings.ini line 95: invalid key: Unsupported key binding: PING`.

Without the option, `truekeys-run<N>.log` says when VODKA's mode is on.

### Antivirus warnings

The installer isn't code-signed yet, and a plug-in that stands in for a game DLL, patches the game's
code and reads the keyboard looks a lot like malware to automatic scanners, so a few engines may
flag it (generic names such as `W32.Malware.…` or `Wacatac…!ml`). On Windows the plug-in ships as
its own file (`truekeys.dll`, the one the installer puts in the game folder) rather than hidden
inside the installer, so each can be checked on its own. Each release lists every file's SHA-256 so
you can check yours on [VirusTotal](https://www.virustotal.com). Everything is built from the source
in this repository ([Build](#build)); you can build it yourself.

Some scan bots also run public YARA rules. Rules that match truekeys and why: `ProgramLanguage_Rust`
and `TTP_lang_rust` (it's written in Rust), `DontDoThatNoReally` (credit-card-number patterns that
match the digit table every Rust program uses to print numbers), `WaterBug_ComRat` (a count of one
common x64 instruction pattern, met by the installer's GUI library).

## What it is

Each key sends the game's **own control actions** for the player's current state (on foot, in
each kind of vehicle, in menus) instead of pretending to be a controller. The mouse turns the
camera inside the game's own camera update and works the menus, the map, the weapon wheel and the
lockpick minigames, and button prompts show keycaps instead of controller buttons.

Nothing from the game is included, and the game's exe isn't changed: the installer puts truekeys
next to **your own copy** of the game (`game.exe`, the supported build below), and your host runs
the game as it always has.

## Supported build

| File | SHA-256 |
|---|---|
| `game.exe` | `e95020b2fa4a721db3df59fdecf75621730ac559d8835252f6c3b658d5a08993` |

The runtime uses fixed code addresses of this build. The installer refuses any other.

## What you need

- Your own copy of the supported `game.exe`.
- A host that runs it on PC, loads the DLLs the game ships beside its exe (larp, larp-amd and
  whiplash do) and delivers raw mouse input (`WM_INPUT`) to the game's window; or
  [PengVIn](#pengvin).

Nothing about the host needs changing. While truekeys is on it ignores the controller input the
host makes from your keyboard and mouse (`host_pad = ignore` in `truekeys.ini`), so keys only do
what `truekeys.ini` says.

## Build

Requirements: [rustup](https://rustup.rs) (the toolchain and Windows target in
`rust-toolchain.toml` install themselves), Python 3 with Pillow, and for the Windows installer
from Linux [cargo-xwin](https://github.com/rust-cross/cargo-xwin).

```sh
cargo build --release -p truekeys-runtime --features standin --target-dir target/standin   # the DLL the installer puts in
cargo build --release -p truekeys-runtime --features pengvin --target-dir target/pengvin   # the one for PengVIn (Linux installer)
python3 tools/build_icon_library.py                                                        # out/input_icons_truekeys.gfx
cd installer
cargo build --release --target x86_64-unknown-linux-gnu                                    # the Linux installer
cargo xwin build --release --target x86_64-pc-windows-msvc                                 # the Windows installer
cd ..
python3 tools/package_release.py                                                           # out/release: the Windows zip, the Linux installer, SHA-256s
```

The installers carry the icon library and the ini, and the Linux one the DLL too (the Windows one
reads `truekeys.dll` from beside itself and checks its SHA-256), so build those first. Tests:
`cargo test --target x86_64-unknown-linux-gnu -p truekeys-host -p truekeys-controls -p truekeys-runtime`, in
`installer/` `cargo test --target x86_64-unknown-linux-gnu`, and
`python3 -m unittest discover -s patcher` (use your host triple). After a change to
`config/truekeys.ini` is committed, run `tools/previous_defaults.py` so updates recognise the old default.

<details>
<summary><b>The older way: a patched copy of the exe</b></summary>

&nbsp;

`patcher/truekeys_patch.py /path/to/game.exe` (after `cargo build --release`) links the runtime
into a copy, `game_truekeys.exe`, next to the original, with the icon library and `truekeys.ini`.
The copy's hash differs from the original's, so hosts that know builds by hash need to be told
it's a patched copy (for larp-amd: `patches/`). The installer needs none of that; it also removes
these copies on Uninstall.

</details>

## Using it

- **Bindings:** `truekeys.ini` next to the game. Saved changes apply within a second while the
  game runs, except `[native]` lines: change those with the game closed. The file documents its own
  format: besides plain actions a key can carry `tap:` / `tap(from-to):` (timed taps), `toggle:`
  (on until pressed again), `key:` (acts as another key), `layer:` (a section in front while it is
  held or toggled), `level:` (steps the trigger pressure) and `weapon:` (weapon slots).
- **Logs** next to the game: `truekeys.log` (start-up, icon library, prompt keycaps) and
  `truekeys-run<N>.log` (bindings read, states, key presses).
- **Mouse** (`[mouse]`): `camera = native` (the default) puts the mouse straight into the cameras'
  own look input, 1:1 with no stick and no lag; `direct`, `look` and `off` are the other ways.
  `sensitivity`, with `aim_sensitivity` (right mouse held) and `vehicle_sensitivity` on top,
  `vertical_sensitivity` and `invert_y`; scopes turn slower by their field of view (`zoom_scale`).
  In vehicles the camera stays where the mouse leaves it (`vehicle_auto_center = off`); `on` is the
  game's own swing back behind the vehicle, `auto` swings back 1.5 s after the mouse last moved.
  While the weapon wheel is held (Tab) the mouse points at a slot (`wheel_sensitivity`).
- **Weapon slots:** 1-6 pick a weapon class (1 unarmed, 2 melee, 3 sidearms, 4 binoculars /
  flashlight / fishing rod, 5 long guns, 6 other firearms / throwables); pressing it again goes to
  that class's next item. The wheel goes through the weapons, gadgets left out; through a scope or
  binoculars it zooms instead.
- **Trigger pressure:** some things read how far a controller's trigger is pulled (gym reps, the
  safe drill, revving). **Tap Alt** to open the pressure meter, move the mouse up / down to set
  0-100%, and tap Alt again to close it; or hold Alt to adjust only while held. The level stays
  where you leave it. For gym reps: hold both mouse buttons to lift, tap Alt, move the mouse slowly
  down to lower the weight, then back up for the next rep without letting go of the buttons. At the
  safe drill, which wants a different pressure on each trigger, the meter opens by itself and splits in two:
  hold both mouse buttons, move the mouse up / down for the left gauge and sideways for the right
  one, as the pictures in the gauges show.
  (Anywhere else, moving the mouse sideways with both buttons held splits it too.) The key,
  the mouse travel and the affected actions are `pressure_key`, `pressure_counts` and
  `pressure_actions`; `pressure_note = off` hides the reminder shown on loading in.
- **Vehicles:** W accelerates at the trigger pressure, 100% unless changed: if a car crawls or
  won't move, raise the meter. For a rev prompt, set the level the engine should hold, then hold W. Q
  opens and closes the vehicle / radio menu, which the mouse works. Motorbike and bicycle lean still
  use the pad's left stick (`Num8` / `Num5`): the game leans only from the stick, a known gap.
- **Minigames:** while a lockpick minigame is open (slim jim, hotwire) the mouse is the right
  stick and W A S D the left one; a `[minigame]` section goes in front for other keys. The snap gun
  has one stick, on the mouse: move it to find the direction the lock wants, left click pulls the
  trigger. Guiding the camera cable at the safe: W / S push and pull, the mouse sideways bends it
  (`wheel_sensitivity`).
- **Menus with the mouse:** the item under the mouse gets the focus, a click picks it (only over
  an item), and the wheel moves up and down. On the map, a click sets a waypoint, a drag moves the
  map, the middle button adds a marker and the side buttons switch tabs. The cursor stays in the
  game's window while the game is in front; Alt+Tab lets it go (`confine_cursor`).
- **Settings with the mouse:** click `<` or `>` on a row to change its value (hold to repeat),
  drag along a 1-10 bar to set it, and drag the scrollbar right of the list to scroll. These send
  the native Left / Right keys, so they work wherever the arrow keys do.
- **F11 / F8** (for finding things out): F11 writes `truekeys-dump-<n>.txt` (the game's controls by
  input context, the camera, the inventory), the menus' focus trees (`truekeys-menu-tree-<n>.txt`)
  and an `INPUT_` name scan (`truekeys-names-<n>.txt`); F8 starts and stops an input recording,
  `truekeys-timeline-<n>.txt`. Notes behind these: [docs/research](docs/research/native-input-notes.md).
- **Fishing:** Scroll down (toward you) to reel in and up to pay out. Each notch turns the
  reel input by 30° while luring and 90° after a successful hook. Left Alt can temporarily
  select the faster rate. Both reel prompts show the scroll-wheel icon.

### Default controls

Every layout is also on the [interactive control map](https://fivenine.github.io/truekeys/). Click a state to open its layout:

<details>
<summary><b>On foot</b></summary>
<p>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/img/foot-dark.png">
  <img alt="On foot: keyboard and mouse bindings" src="docs/img/foot-light.png" width="100%">
</picture>
</p>
</details>

<details>
<summary><b>Aiming (right mouse held)</b></summary>
<p>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/img/aim-dark.png">
  <img alt="Aiming (right mouse held): keyboard and mouse bindings" src="docs/img/aim-light.png" width="100%">
</picture>
</p>
</details>

<details>
<summary><b>Weapon wheel (Tab held)</b></summary>
<p>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/img/wheel-dark.png">
  <img alt="Weapon wheel (Tab held): keyboard and mouse bindings" src="docs/img/wheel-light.png" width="100%">
</picture>
</p>
</details>

<details>
<summary><b>Car & motorbike</b></summary>
<p>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/img/car-dark.png">
  <img alt="Car & motorbike: keyboard and mouse bindings" src="docs/img/car-light.png" width="100%">
</picture>
</p>
</details>

<details>
<summary><b>Radio menu</b> (Q in a car)</summary>
<p>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/img/radio-dark.png">
  <img alt="Radio menu (Q in a car): keyboard and mouse bindings" src="docs/img/radio-light.png" width="100%">
</picture>
</p>
</details>

<details>
<summary><b>Bicycle</b></summary>
<p>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/img/bicycle-dark.png">
  <img alt="Bicycle: keyboard and mouse bindings" src="docs/img/bicycle-light.png" width="100%">
</picture>
</p>
</details>

<details>
<summary><b>Boat</b></summary>
<p>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/img/boat-dark.png">
  <img alt="Boat: keyboard and mouse bindings" src="docs/img/boat-light.png" width="100%">
</picture>
</p>
</details>

<details>
<summary><b>Helicopter & plane</b></summary>
<p>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/img/air-dark.png">
  <img alt="Helicopter & plane: keyboard and mouse bindings" src="docs/img/air-light.png" width="100%">
</picture>
</p>
</details>

<details>
<summary><b>Parachute</b></summary>
<p>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/img/parachute-dark.png">
  <img alt="Parachute: keyboard and mouse bindings" src="docs/img/parachute-light.png" width="100%">
</picture>
</p>
</details>

<details>
<summary><b>Lockpicking minigames</b></summary>
<p>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/img/lockpick-dark.png">
  <img alt="Lockpicking minigames: keyboard and mouse bindings" src="docs/img/lockpick-light.png" width="100%">
</picture>
</p>
</details>

<details>
<summary><b>Menus & map</b></summary>
<p>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/img/menu-dark.png">
  <img alt="Menus & map: keyboard and mouse bindings" src="docs/img/menu-light.png" width="100%">
</picture>
</p>
</details>

## Troubleshooting

Click a problem to open it. When asking for help, include `truekeys.log`, the newest
`truekeys-run<N>.log` and your host's log from the start of the run.

<details>
<summary><b>Installed, but nothing changes in the game (no <code>truekeys.log</code> next to it)</b></summary>

&nbsp;

**Cause.** truekeys isn't in place, or the game was started from another folder.

**Fix.** Run the installer on the folder the host starts the game from and check it says
*installed and up to date*. Verifying or updating the game's files puts the game's own
`amd_fidelityfx_loader_xbox.dll` back; install again afterwards.

</details>

<details>
<summary><b>I used the older patched exe (<code>game_truekeys.exe</code>) before</b></summary>

&nbsp;

Start the game's own exe again, and take out what the older way needed: `LARP_RETAIL_EXE`,
`LARP_CONTROLS=native` and the larp-amd patch aren't needed any more (keep `LARP_CONTROLS` on
anything but `pad`). The installer's **Uninstall** removes the old copy; if it finds one, truekeys
stays off inside it so the two never run at once.

</details>

<details>
<summary><b>Keys do two things at once (a key also presses a controller button)</b></summary>

&nbsp;

**Cause.** `host_pad = keep` in `truekeys.ini`, so the host's own keyboard-to-controller mapping
counts too.

**Fix.** Set `host_pad = ignore` (the default). A controller then needs `host_pad = keep` (or the game without truekeys).

</details>

<details>
<summary><b>The mouse doesn't turn the camera</b></summary>

&nbsp;

**Cause.** truekeys reads raw mouse input (`WM_INPUT`) from the game's window, and the host isn't
delivering it. `truekeys-run<N>.log` then says *no WM_INPUT has reached the mod's window hook*.

**Fix.** Use the host's keyboard & mouse mode (larp-amd: the default, or `LARP_CONTROLS=mnk`; not
`pad`), and click into the game window once so it captures the mouse.

</details>

<details>
<summary><b>PengVIn: nothing changes in the game, or the mouse does nothing</b></summary>

&nbsp;

**Cause.** Either truekeys isn't set up for PengVIn, PengVIn's own keyboard mode is still on, or
truekeys found no display connection to read the mouse from.

**Fix.** Run the installer with **I use PengVIn** ticked. If `truekeys.log` says *PengVIn's
own keyboard and mouse mode is on*, see [PengVIn](#pengvin) for the two settings. In
`truekeys-run<N>.log`, *MOUSE listening: …* says where the mouse comes from; *not listening* says
why it doesn't.

</details>

<details>
<summary><b>The car camera swings back behind the car, or the mouse turns too fast or slow</b></summary>

&nbsp;

**Cause.** `[mouse]` in `truekeys.ini`: `vehicle_auto_center = on` (the game's own swing back), or
the sensitivities.

**Fix.** `vehicle_auto_center = off` keeps the camera where the mouse leaves it (`auto`: until the
mouse has been still for 1.5 s). `sensitivity` sets the overall speed; `aim_sensitivity`,
`vehicle_sensitivity` and `vertical_sensitivity` multiply it. Saved changes apply at once.

</details>

<details>
<summary><b>Prompts show controller buttons, or two kinds of keycaps</b></summary>

&nbsp;

**Cause.** The host replaces the prompts itself, or truekeys didn't find its icon library.

**Fix.** Switch the host's own prompt replacement off (larp-amd: `LARP_PROMPTS=xbox`), and check
that `input_icons_truekeys.gfx` is next to the game's exe. `truekeys.log` says
*library: … loaded* when it found it.

</details>

<details>
<summary><b>The installer says "No supported game exe in this folder"</b></summary>

&nbsp;

**Cause.** The folder has no exe, or your `game.exe` is a different version.

**Fix.** Pick the folder with the game's `.exe`. Only the build with the SHA-256 under
[Supported build](#supported-build) works.

</details>

<details>
<summary><b>A new control from an update does nothing (e.g. Q for the radio menu)</b></summary>

&nbsp;

**Cause.** Your `truekeys.ini` is from before the update, and the update didn't upgrade it (older
patchers kept an existing file as it was).

**Fix.** Run the installer and press **Update** (or **Reinstall**): it upgrades your file and keeps
your own changes, and says which. Without the installer:

```sh
python3 patcher/ini_upgrade.py /path/to/game/truekeys.ini
```

It prints which of your changes it kept; `--dry-run` only shows that. The old file stays next to it
as `truekeys.ini.before-<n>`.

</details>

## How it works

- **Installer** (`installer/`, egui): finds the game exe by SHA-256, keeps the game's FidelityFX
  loader under another name and puts the runtime in its place (built with `--features standin`: a
  DLL whose entry starts truekeys and whose five exports jump to the original's), writes the icon
  library, writes or upgrades `truekeys.ini`. On Windows it reads the runtime from `truekeys.dll`
  beside itself (checked by SHA-256), hashes with the system's SHA-256 (CNG) and draws its window
  with the system's fonts, so it carries no other program, hash code or font data of its own; the
  Linux installer is one file with everything inside.
- **Stand-in start-up** (`crates/runtime/src/standin.rs`): the host maps the game's DLLs and calls
  their entry before the game's own; truekeys' entry checks the image is the supported build
  (header time stamp and size) and starts the plug-in there, before any game code runs.
- **Runtime** (`crates/runtime`, a freestanding DLL): finds the Windows functions
  it needs through the game's import table and the loaded system modules, serves the icon
  library to every UI movie that asks for the game's own, swaps controller icons in prompts for
  the keycaps of the keys bound to them, and starts the controls.
- **Controls** (`crates/controls`): per frame (from the game's pad update) reads the keys, works out
  the player's state, and hands the bound actions' values to the game's action readers. Most
  keys are native bindings: the game's own keyboard device is attached to the player's controls
  and each action gets the key as its source, so the game itself decides what is active. The rest
  goes through the game's own functions, reached by redirected call sites (and one UI vtable slot)
  checked against the supported build: the cameras' look input (`camera.rs`), the menus' focus, Settings controls and hover
  (`menu.rs`), the world map's camera (`worldmap.rs`), weapon slots through the game's equip
  function (`weapons.rs`), the pressure meter as a small movie of our own on the game's UI (`ui.rs`,
  `meter.rs`), the note in the game's help text box (`toast.rs`), and the action readers and pad
  writers (`hooks.rs`).
- **Host layer** (`crates/host`): Windows plumbing without a C runtime: allocator, files, log,
  checked call-site redirects. On PengVIn (`native.rs`; told by the missing Windows module list) the
  functions come through the game's own `GetProcAddress`, the few it doesn't have are ours on the C
  library in the process, and the mouse is read on PengVIn's own Wayland connection with an event
  queue of ours, or from X11 raw events.
- **Icon library** (`tools/build_icon_library.py`): written from scratch (SWF / Scaleform GFx
  tags, AVM2 bytecode) with the pictures in `assets/`; only the class names the game looks icons
  up by come from the game.

## Layout

```
crates/host       Windows plumbing (no_std)
crates/controls   the controls
crates/runtime    the runtime (keycaps, start-up); with --features standin, the DLL the installer puts in
                  (--features pengvin: the one for PengVIn)
installer/        the installer (Windows and Linux)
patcher/          the older patcher, ini_upgrade.py (brings an old truekeys.ini up to date)
tools/            build_icon_library.py, previous_defaults.py (config/previous from git), package_release.py
assets/keycaps    keycap and stick pictures (glyphs.bin = keycap order)
assets/kenney     Kenney "Input Prompts" pictures used for controller buttons
config/           default truekeys.ini; previous/: every earlier default (for the upgrade)
docs/             the control map page (GitHub Pages) and the README images
docs/research     notes on the game's control system, Ghidra scripts
data/actions.tsv  the game's action table: index, name hash, name (where used)
patches/          larp-amd changes only the older patched exe needs
```

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md) first: native keyboard & mouse only (never controller
input), and one key per function. AI agents: [AGENTS.md](AGENTS.md).

## License

[GNU General Public License v3.0](LICENSE) for everything except the third-party content listed in
[THIRD-PARTY.md](THIRD-PARTY.md). You can use, change and share truekeys, but if you pass on a copy or
a changed version, it has to stay under the GPL, with its source available.
