# Built assets

`input_icons_truekeys.gfx` is TrueKeys' keycap icon library, generated from
`../keycaps/glyphs.bin` and the pictures in `../` by `../../tools/build_icon_library.py`
(Python 3 with Pillow). VODKA embeds it and writes it to `truekeys\` beside
`vodka.exe` when that file is missing, so no installer has to run.

Regenerate with:

```
python3 tools/build_icon_library.py
```

from the repository root (in this copy, `python3 third-party/truekeys/tools/build_icon_library.py`).
