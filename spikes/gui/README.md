# GUI spike

The ten tests of [`docs/design/gui.md` section 22](../../docs/design/gui.md#22-the-phase-5-spike). Results are in
[`docs/design/gui-spike.md`](../../docs/design/gui-spike.md).

Throwaway code. It is its own cargo workspace and uses the mockups in `docs/design/gui/ui/` by path. Phase 5 copies
the parts listed in the report.

    cargo build --release
    ./target/release/gui-spike <test>

| Command | Test | What it does |
|---|---|---|
| `drop --selftest` | 1 | Drives the platform's own drop path with 1 and then 20 files |
| `drop` | 1 | A window to drop files on by hand |
| `dragout --auto` | 2, 4 | Drags out without a button held, and checks what keeps running |
| `dragout` | 2, 4 | A window to drag rows out of by hand |
| `openfile` | 3 | macOS only, run as a bundle by `scripts/run-macos.sh` |
| `frames [--renderer femtovg] [--size 720x540] [--probe]` | 5 | Frame times with 100,000 rows |
| `behind [--renderer femtovg]` | | Whether a window that is covered or not active is still redrawn |
| `startup` | 6 | Start to first frame, both renderers |
| `snap <renderer> <folder>` | 6 | Saves the window's pixels, to compare the renderers |
| `a11y` | 7 | Reads the UI Automation (Windows) or NSAccessibility (macOS) tree |
| `a11y --hold` | 7 | A window that changes by itself, for a screen reader |
| `second --selftest` | 8 | Several launches against one another |
| `second window` | 8 | A first instance, to see it come to the front |
| `focus` | 9 | Tab order, sheets and list keys, on Slint's testing backend |
| `scale` | 10 | Display scale changes and Windows' text size |

Every check prints `PASS`, `FAIL` or `NEEDS HANDS`, and a run ends with `SUMMARY`. `FAIL` in `focus` and `a11y` is
expected: those are findings about the mockups.

On macOS run `scripts/run-macos.sh`, on Linux `scripts/run-linux.sh`.
