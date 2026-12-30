"""Render the mockups with slint-viewer.

    python tools/render.py path/to/slint-viewer [scene-prefix ...]

Needs slint-viewer 1.19 or newer and Pillow. Writes png/<scene>-<light|dark>.png at 2x.
"""
import json
import os
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from PIL import Image

from scenes import NO_LABEL, SCENES

HERE = Path(__file__).resolve().parent.parent


def render(viewer, name, scene, dark, tmp):
    data = {"label": NO_LABEL, **{k: v for k, v in scene.items() if k not in ("size", "folder")}, "dark": dark}
    tag = f"{name}-{'dark' if dark else 'light'}"
    source = Path(tmp) / f"{tag}.json"
    source.write_text(json.dumps(data), encoding="utf-8")
    out = HERE / scene.get("folder", "png") / f"{tag}.png"
    width, height = scene["size"]
    result = subprocess.run(
        [viewer, "--edition", "1.19", "--style", "fluent-dark" if dark else "fluent-light",
         "--load-data", str(source), "--size", f"{width}x{height}", "--screenshot", str(out),
         str(HERE / "ui" / "app-window.slint")],
        env={**os.environ, "SLINT_SCALE_FACTOR": "2"}, capture_output=True, text=True, encoding="utf-8", timeout=60)
    if result.returncode or not out.exists():
        return f"{tag}: FAILED\n{result.stderr or result.stdout}"
    image = Image.open(out).convert("RGB").quantize(128, dither=Image.Dither.NONE)
    image.save(out, optimize=True)
    return f"{tag}: {image.width}x{image.height}, {out.stat().st_size // 1024} KB" + (f"\n{result.stderr}" if result.stderr else "")


def main():
    viewer, *wanted = sys.argv[1:]
    jobs = [(n, s, d) for n, s in SCENES.items() for d in (False, True) if not wanted or n.startswith(tuple(wanted))]
    with tempfile.TemporaryDirectory() as tmp, ThreadPoolExecutor(6) as pool:
        for line in pool.map(lambda j: render(viewer, *j, tmp), jobs):
            print(line)


if __name__ == "__main__":
    main()
