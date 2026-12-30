# GUI mockups

The specification is [`../gui.md`](../gui.md). Everything here is source for it.

| Path | What it is |
|---|---|
| `ui/*.slint` | The interface as working Slint components. Phase 5 starts from these files |
| `ui/theme.slint` | Every colour, size and duration |
| `ui/fonts/` | Atkinson Hyperlegible Next, SIL Open Font License 1.1 (`OFL.txt`) |
| `ui/icons/` | Phosphor Icons, MIT (`LICENSE-phosphor.txt`) |
| `app-icon.svg` | The app icon, drawn for this project |
| `tools/scenes.py` | The data behind each picture |
| `tools/render.py` | Renders `png/`, and the scenes of phase 7 into `../packaging/png/` |
| `tools/contrast.py` | Measures contrast from `theme.slint` |
| `png/` | One picture for each state, light and dark, at 2x |

To render again, get `slint-viewer` 1.19.1 from the Slint release page and `pip install pillow`:

    python tools/render.py path/to/slint-viewer        # all of them
    python tools/render.py path/to/slint-viewer 03 11  # only these
    python tools/contrast.py

The pictures show the window's contents. The title bar is the system's own, so it is not drawn.
