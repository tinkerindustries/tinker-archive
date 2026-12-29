"""Measure every text and control pair in ui/theme.slint. Exits 1 if one is too low.

    python tools/contrast.py

Text needs 4.5:1. Control outlines, icons that carry meaning, focus rings and progress need 3:1 (WCAG 2.2 AA).
"""
import re
import sys
from pathlib import Path

THEME = (Path(__file__).resolve().parent.parent / "ui" / "theme.slint").read_text(encoding="utf-8")
PAIRS = [
    ("on-mat", "mat", 4.5), ("on-mat-muted", "mat", 4.5), ("on-mat", "mat-raised", 4.5),
    ("on-signal", "signal", 4.5), ("on-signal", "signal-hover", 4.5), ("on-signal", "signal-press", 4.5),
    ("ink", "surface", 4.5), ("ink", "surface-sunk", 4.5), ("ink", "row-hover", 4.5), ("ink", "row-selected", 4.5),
    ("ink-muted", "surface", 4.5), ("ink-muted", "surface-sunk", 4.5), ("ink-muted", "row-hover", 4.5), ("ink-muted", "row-selected", 4.5),
    ("accent-ink", "surface", 4.5), ("danger-ink", "surface", 4.5), ("danger-ink", "row-hover", 4.5),
    ("warning-ink", "surface", 4.5), ("warning-ink", "row-hover", 4.5), ("surface", "accent-ink", 4.5),
    ("signal", "mat", 3), ("mat-tick", "mat", 3), ("control-border", "surface", 3), ("control-border", "row-hover", 3),
    ("accent-ink", "row-selected", 3), ("folder", "surface", 3), ("folder", "row-selected", 3),
]


def colours(dark):
    found = {}
    for name, value in re.findall(r"<color> ([\w-]+): ([^;]+);", THEME):
        hexes = re.findall(r"#[0-9a-f]{6,8}", value)
        found[name] = hexes[0] if dark or len(hexes) == 1 else hexes[1]
    return found


def luminance(colour):
    parts = [int(colour[i:i + 2], 16) / 255 for i in (1, 3, 5)]
    r, g, b = (c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4 for c in parts)
    return 0.2126 * r + 0.7152 * g + 0.0722 * b


def ratio(a, b):
    high, low = sorted((luminance(a), luminance(b)), reverse=True)
    return (high + 0.05) / (low + 0.05)


failed = False
light, dark = colours(False), colours(True)
print("| Foreground | Background | Needs | Light | Dark |\n|---|---|---|---|---|")
for fg, bg, need in PAIRS:
    values = [ratio(c[fg], c[bg]) for c in (light, dark)]
    failed |= min(values) < need
    print(f"| `{fg}` | `{bg}` | {need} | " + " | ".join(f"{v:.1f}" + ("" if v >= need else " LOW") for v in values) + " |")
sys.exit(failed)
