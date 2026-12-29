"""Draws the icons of phase 7 as SVG and renders them at the sizes that are used.

    python tools/icons.py path/to/chromium-or-headless-shell

Needs fonttools and Pillow. Writes icons/*.svg, png/icons-*.png. The letters are the outlines of Atkinson Hyperlegible
Next, so the SVG files need no font.
"""
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from fontTools.pens.boundsPen import BoundsPen
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont
from PIL import Image, ImageDraw, ImageFont

HERE = Path(__file__).resolve().parent.parent
FONTS = HERE.parent / "gui" / "ui" / "fonts"
SEMI = FONTS / "AtkinsonHyperlegibleNext-SemiBold.ttf"
MAT, PAPER, FOLD, SIGNAL, INK, EDGE = "#17513d", "#fcfdfc", "#b9d3c6", "#f4c63d", "#1d1a05", "#74847b"
TYPES = {"zip": "ZIP", "7z": "7z", "rar": "RAR", "tar": "TAR", "gz": "GZ"}


def svg(size, body):
    return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}">\n{body}\n</svg>\n'


# 16px: whole pixels only. Three ticks, a blunt fold, and the mat to the very edge.
APP_16 = svg(16, f"""  <rect width="16" height="16" rx="3" fill="{MAT}"/>
  <path d="M5 9V2h4l3 3v4z" fill="{PAPER}"/>
  <path d="M9 2l3 3H9z" fill="{FOLD}"/>
  <rect x="2" y="9" width="12" height="5" rx="1" fill="{SIGNAL}"/>
  <path d="M4 11h1v3H4zM7 11h2v3H7zM11 11h1v3h-1z" fill="{INK}"/>""")

# 20px, the small icon on 125% screens. Its own drawing: the 16px one would blur.
APP_20 = svg(20, f"""  <rect width="20" height="20" rx="4" fill="{MAT}"/>
  <path d="M6 12V3h5l3 3v6z" fill="{PAPER}"/>
  <path d="M11 3l3 3h-3z" fill="{FOLD}"/>
  <rect x="2" y="12" width="16" height="6" rx="1" fill="{SIGNAL}"/>
  <path d="M5 14h1v4H5zM9 14h2v4H9zM14 14h1v4h-1z" fill="{INK}"/>""")

# 24px, for 150% screens: the same again, on this grid.
APP_24 = svg(24, f"""  <rect width="24" height="24" rx="4" fill="{MAT}"/>
  <path d="M7 14V4a1 1 0 0 1 1-1h5l4 4v7z" fill="{PAPER}"/>
  <path d="M13 3l4 4h-4z" fill="{FOLD}"/>
  <rect x="3" y="14" width="18" height="7" rx="1.5" fill="{SIGNAL}"/>
  <path d="M6 16h1v5H6zM11 16h2v5h-2zM17 16h1v5h-1z" fill="{INK}"/>""")

APP_BODY = f"""<path d="M74 146V54a10 10 0 0 1 10-10h62l36 36v66z" fill="{PAPER}"/>
    <path d="M146 44l36 36h-28a8 8 0 0 1-8-8z" fill="{FOLD}"/>
    <path d="M44 146h168v52a14 14 0 0 1-14 14H58a14 14 0 0 1-14-14z" fill="{SIGNAL}"/>
    <path d="M68 212v-34M98 212v-20M128 212v-34M158 212v-20M188 212v-34" stroke="{INK}" stroke-width="9" fill="none"/>"""
# macOS: an 824 square in a 1024 canvas, corner radius 185.4, and the soft shadow of Apple's template.
APP_MACOS = svg(1024, f"""  <defs><filter id="s" x="-10%" y="-10%" width="120%" height="125%">
    <feDropShadow dx="0" dy="10" stdDeviation="10" flood-color="#000" flood-opacity="0.3"/></filter></defs>
  <rect x="100" y="100" width="824" height="824" rx="185.4" fill="{MAT}" filter="url(#s)"/>
  <g transform="translate(100 100) scale(3.5517) translate(-12 -12)">
    {APP_BODY}
  </g>""")


# The same at 16px, where the margin is one pixel and the shadow is left out.
APP_MACOS_16 = svg(16, f"""  <rect x="1" y="1" width="14" height="14" rx="3" fill="{MAT}"/>
  <path d="M5 9V3h4l2 2v4z" fill="{PAPER}"/>
  <path d="M9 3l2 2H9z" fill="{FOLD}"/>
  <rect x="3" y="9" width="10" height="4" fill="{SIGNAL}"/>
  <path d="M4 11h1v2H4zM7 11h2v2H7zM11 11h1v2h-1z" fill="{INK}"/>""")


def outlines(text, x, y, width, height):
    """The word as one path, centred in a box, as tall as fits."""
    font = TTFont(SEMI)
    glyphs, names = font.getGlyphSet(), font.getBestCmap()
    placed, at = [], 0
    for letter in text:
        glyph = glyphs[names[ord(letter)]]
        placed.append((glyph, at))
        at += glyph.width
    bounds = BoundsPen(glyphs)
    for glyph, dx in placed:
        glyph.draw(TransformPen(bounds, (1, 0, 0, 1, dx, 0)))
    x0, y0, x1, y1 = bounds.bounds
    scale = min(height / (font["OS/2"].sCapHeight), width / (x1 - x0))
    tx = x + (width - (x1 - x0) * scale) / 2 - x0 * scale
    ty = y + (height + (y1 - y0) * scale) / 2 + y0 * scale
    pen = SVGPathPen(glyphs, ntos=lambda v: f"{v:.1f}".rstrip("0").rstrip("."))
    for glyph, dx in placed:
        glyph.draw(TransformPen(pen, (scale, 0, 0, -scale, tx + dx * scale, ty)))
    return pen.getCommands()


# A page that wears the window's label: the mat, with the ruler along its bottom edge.
def file_icon(word):
    return svg(256, f"""  <path d="M50 14h106l54 54v164a10 10 0 0 1-10 10H50a10 10 0 0 1-10-10V24a10 10 0 0 1 10-10z" fill="{PAPER}" stroke="{EDGE}" stroke-width="6"/>
  <path d="M156 14l54 54h-44a10 10 0 0 1-10-10z" fill="{FOLD}" stroke="{EDGE}" stroke-width="6" stroke-linejoin="round"/>
  <path d="M24 104h208v80H24z" fill="{MAT}"/>
  <path d="M24 184h208v32H24z" fill="{SIGNAL}"/>
  <path d="M48 216v-20M80 216v-12M112 216v-20M144 216v-12M176 216v-20M208 216v-12" stroke="{INK}" stroke-width="7" fill="none"/>
  <path d="{outlines(word, 36, 118, 184, 52)}" fill="{PAPER}"/>""")


FILE_16 = svg(16, f"""  <path d="M2.5 .5h7l4 4v11h-11z" fill="{PAPER}" stroke="{EDGE}"/>
  <path d="M9.5 .5v4h4" fill="{FOLD}" stroke="{EDGE}"/>
  <path d="M1 7h14v4H1z" fill="{MAT}"/>
  <path d="M1 11h14v2H1z" fill="{SIGNAL}"/>""")
FILE_20 = svg(20, f"""  <path d="M3.5 .5h9l4 4v15h-13z" fill="{PAPER}" stroke="{EDGE}"/>
  <path d="M12.5 .5v4h4" fill="{FOLD}" stroke="{EDGE}"/>
  <path d="M1 8h18v6H1z" fill="{MAT}"/>
  <path d="M1 14h18v3H1z" fill="{SIGNAL}"/>
  <path d="M4 15h1v2H4zM8 15h1v2H8zM11 15h1v2h-1zM15 15h1v2h-1z" fill="{INK}"/>""")
FILE_24 = svg(24, f"""  <path d="M4.5 1.5h10l5 5v16h-15z" fill="{PAPER}" stroke="{EDGE}"/>
  <path d="M14.5 1.5v5h5" fill="{FOLD}" stroke="{EDGE}"/>
  <path d="M2 10h20v7H2z" fill="{MAT}"/>
  <path d="M2 17h20v3H2z" fill="{SIGNAL}"/>
  <path d="M5 18h1v2H5zM9 18h1v2H9zM14 18h1v2h-1zM18 18h1v2h-1z" fill="{INK}"/>""")


def icons():
    made = {"app-16": APP_16, "app-20": APP_20, "app-24": APP_24, "app-macos": APP_MACOS, "app-macos-16": APP_MACOS_16, "file-16": FILE_16,
            "file-20": FILE_20, "file-24": FILE_24}
    made |= {f"file-{name}": file_icon(word) for name, word in TYPES.items()}
    for name, text in made.items():
        (HERE / "icons" / f"{name}.svg").write_text(text, encoding="utf-8", newline="\n")


def shoot(browser, page, out, width, height, scale=1):
    subprocess.run([browser, "--headless", "--disable-gpu", "--hide-scrollbars", "--allow-file-access-from-files",
                    f"--force-device-scale-factor={scale}", "--default-background-color=00000000",
                    f"--window-size={width},{height}", f"--screenshot={out}", page.as_uri()],
                   check=True, capture_output=True, timeout=60)


def art(name, size):
    """Which drawing is used at which size. This is the table in packaging.md."""
    small = size if size in (16, 20, 24) else None
    if name == "app":
        return HERE / "icons" / f"app-{small}.svg" if small else HERE.parent / "gui" / "app-icon.svg"
    if name == "macos":
        return HERE / "icons" / ("app-macos-16.svg" if size == 16 else "app-macos.svg")
    return HERE / "icons" / (f"file-{small}.svg" if small else f"file-{name}.svg")


def render(browser, tmp, name, size):
    page, out = Path(tmp) / f"{name}-{size}.html", Path(tmp) / f"{name}-{size}.png"
    page.write_text(f'<body style="margin:0"><img src="{art(name, size).as_uri()}" width={size} height={size} style="display:block">',
                    encoding="utf-8")
    shoot(browser, page, out, max(size, 64), max(size, 64))
    return (name, size), Image.open(out).convert("RGBA").crop((0, 0, size, size))


def sheet(images, names, sizes, out, zoom_to=None):
    """Each icon at its true size on light and dark, then the small ones enlarged without smoothing."""
    font = ImageFont.truetype(str(FONTS / "AtkinsonHyperlegibleNext-Regular.ttf"), 14)
    gap, column = 22, max(sizes) + 22
    wide = sum(s + gap for s in sizes) + sum(s * 6 + gap for s in sizes if s <= 24) + gap
    tall = sum(max(max(sizes), 24 * 6 if min(sizes) <= 24 else 0) + gap for _ in names) + 40
    page = Image.new("RGB", (wide * 2, tall), "#f9f9f9")
    draw = ImageDraw.Draw(page)
    draw.rectangle((wide, 0, wide * 2, tall), fill="#202020")
    for half, ink in ((0, "#333"), (wide, "#ddd")):
        y = gap
        for name in names:
            x = half + gap
            row = max(max(sizes), 24 * 6 if min(sizes) <= 24 else 0)
            for size in sizes:
                image = images[name, size]
                page.paste(image, (x, y + row - size), image)
                x += size + gap
            for size in (s for s in sizes if s <= 24):
                image = images[name, size].resize((size * 6, size * 6), Image.Resampling.NEAREST)
                page.paste(image, (x, y + row - size * 6), image)
                x += size * 6 + gap
            y += row + gap
        x = half + gap
        for size in sizes:
            draw.text((x, tall - 32), str(size), fill=ink, font=font)
            x += size + gap
        for size in (s for s in sizes if s <= 24):
            draw.text((x, tall - 32), f"{size}, enlarged", fill=ink, font=font)
            x += size * 6 + gap
    page.quantize(200, dither=Image.Dither.NONE).save(out, optimize=True)


def main():
    browser = sys.argv[1]
    icons()
    sizes = [16, 20, 24, 32, 48, 64, 128]
    jobs = [(n, s) for n in ["app", *TYPES] for s in sizes] + [("macos", s) for s in (16, 32, 64, 128, 256)]
    with tempfile.TemporaryDirectory() as tmp, ThreadPoolExecutor(6) as pool:
        images = dict(pool.map(lambda j: render(browser, tmp, *j), jobs))
    sheet(images, ["app"], sizes, HERE / "png" / "icons-app.png")
    sheet(images, list(TYPES), sizes, HERE / "png" / "icons-files.png")
    sheet(images, ["macos"], [16, 32, 64, 128, 256], HERE / "png" / "icons-macos.png")


if __name__ == "__main__":
    main()
