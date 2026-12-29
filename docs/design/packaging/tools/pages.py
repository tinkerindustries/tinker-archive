"""Draws the installer's pages. Pictures of the plan, not of Inno Setup itself: its own drawing wins.

    python tools/pages.py path/to/chromium-or-headless-shell

Needs Pillow. Writes png/setup-*.png, light above dark, at 2x.
"""
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from PIL import Image

from icons import HERE, shoot

ICON = (HERE.parent / "gui" / "app-icon.svg").as_uri()
SIDE = (HERE / "icons" / "installer-side.svg").as_uri()

CSS = """
*{box-sizing:border-box;margin:0} body{width:640px;padding:16px;font:12px/1.45 'Segoe UI',sans-serif;background:VAR_DESK}
.w{width:608px;border:1px solid VAR_EDGE;border-radius:8px;overflow:hidden;background:VAR_BG;color:VAR_INK}
.t{height:32px;display:flex;align-items:center;padding-left:10px;gap:8px;font-size:12px}.t img{width:16px}.t b{margin-left:auto;font:14px 'Segoe UI';padding:0 16px}
.h{height:58px;background:VAR_HEAD;display:flex;align-items:center;padding:0 14px 0 22px;border-bottom:1px solid VAR_LINE}.h div{flex:1}.h strong{display:block;font-size:12.5px}.h img{width:44px}
.b{height:290px;padding:18px 40px}.b p{margin-bottom:12px}.g{margin:12px 0 5px}.c{display:flex;gap:8px;align-items:center;margin:0 0 6px 12px}
.x{width:14px;height:14px;border:1px solid VAR_BOX;border-radius:3px;background:VAR_FIELD;flex:none;text-align:center;font:11px/12px 'Segoe UI'}.x.on{background:#005fb8;border-color:#005fb8;color:#fff}
.x.o{border-radius:7px}
.f{height:48px;border-top:1px solid VAR_LINE;display:flex;justify-content:flex-end;align-items:center;gap:8px;padding-right:14px;background:VAR_BG}
.k{min-width:82px;height:25px;border:1px solid VAR_BOX;border-radius:4px;background:VAR_BTN;text-align:center;line-height:22px;padding:0 10px}.k.d{border:2px solid #0067c0;line-height:20px}
.bar{height:16px;border:1px solid VAR_BOX;margin:8px 0;background:VAR_FIELD}.bar i{display:block;height:100%;width:62%;background:#06b025}.list{border:1px solid VAR_BOX;background:VAR_FIELD;height:74px;padding:6px 8px;margin-bottom:12px}
.fin{display:flex;height:348px}.fin img{width:164px;height:348px;object-fit:cover}.fin div.r{padding:22px 24px}.fin h1{font-size:16px;font-weight:600;margin-bottom:12px}
.m{padding:22px 24px;display:flex;gap:16px}.m img{width:32px;height:32px}
"""
LIGHT = dict(DESK="#dfe5e2", EDGE="#a9a9a9", BG="#f3f3f3", INK="#1a1a1a", HEAD="#ffffff", LINE="#dcdcdc", BOX="#8a8a8a", FIELD="#ffffff", BTN="#fdfdfd")
DARK = dict(DESK="#0d0f0e", EDGE="#4a4a4a", BG="#202020", INK="#f2f2f2", HEAD="#2b2b2b", LINE="#3a3a3a", BOX="#9a9a9a", FIELD="#2d2d2d", BTN="#333333")


def window(title, inner):
    return f'<div class=w><div class=t><img src="{ICON}">{title}<b>✕</b></div>{inner}</div>'


def keys(buttons):
    return "".join(f'<div class="k{" d" if i == 0 else ""}">{b}</div>' for i, b in enumerate(buttons))


def page(heading, text, body, buttons):
    return window("Set up Tinker Archive", f'<div class=h><div><strong>{heading}</strong>{text}</div><img src="{ICON}"></div>'
                  f'<div class=b>{body}</div><div class=f>{keys(buttons)}</div>')


def tick(text, on=False, radio=False):
    mark = ("●" if radio else "✓") if on else ""
    return f'<div class=c><span class="x{" on" if on else ""}{" o" if radio else ""}">{mark}</span>{text}</div>'


def box(text, buttons):
    return window("Remove Tinker Archive", f'<div class=m><img src="{ICON}"><div>{text}</div></div><div class=f>{keys(buttons)}</div>')


CHOICES = ("<p>Tinker Archive works without any of these. None of them changes which app opens your archives: "
           "Windows asks you about that itself.</p>"
           "<div class=g>Opening archives</div>{0}<div class=g>Right-click menu of archives</div>{1}{2}<div class=g>Terminal</div>{3}")
LINES = ["Offer Tinker Archive for opening archives", "Extract here", "Extract to folder", "Make the tka command available (adds it to PATH)"]
PAGES = {
    "setup-1-choices": page("Choose what to add", "All of it is off unless you tick it. Run Setup again to change it.",
                            CHOICES.format(*map(tick, LINES)), ["Install", "Cancel"]),
    "setup-2-in-use": page("Tinker Archive is open", "It has to close before its files can be replaced.",
                           "<p>These programs are using files that Setup needs to replace:</p><div class=list>Tinker Archive</div>"
                           "<p>Setup can ask them to close. If one is still extracting, it asks you first.</p>"
                           + tick("Close them", True, True) + tick("Leave them open", False, True), ["Next", "Cancel"]),
    "setup-3-installing": page("Installing", "This takes a few seconds.",
                               "<p style='margin-top:20px'>Copying files…</p><div class=bar><i></i></div>", ["Cancel"]),
    "setup-4-finished": window("Set up Tinker Archive",
                               f'<div class=fin><img src="{SIDE}"><div class=r><h1>Tinker Archive is installed</h1>'
                               "<p style='margin-bottom:16px'>Start it from the Start menu, then open an archive or drop one on its window.</p>"
                               + tick("Start Tinker Archive") + tick("Choose default apps in Windows Settings")
                               + f"</div></div><div class=f>{keys(['Finish'])}</div>"),
    "setup-5-remove": box("Remove Tinker Archive?<br><br>Your archives, the files you extracted and your settings are not touched.", ["Yes", "No"]),
    "setup-6-remove-running": box("Tinker Archive or tka is still running.<br><br>Close it or let it finish, then choose Try again. "
                                  "Nothing has been removed yet.", ["Try again", "Cancel"]),
}


def draw(browser, tmp, name, body):
    cut = []
    for scheme, colours in (("light", LIGHT), ("dark", DARK)):
        css = CSS
        for key, value in colours.items():
            css = css.replace(f"VAR_{key}", value)
        source, out = Path(tmp) / f"{name}-{scheme}.html", Path(tmp) / f"{name}-{scheme}.png"
        source.write_text(f"<!DOCTYPE html><meta charset=utf-8><style>{css}</style>{body}", encoding="utf-8")
        shoot(browser, source, out, 640, 520, 2)
        shot = Image.open(out).convert("RGB")
        # Cut to the window it holds.
        ground = shot.getpixel((0, 0))
        rows = [y for y in range(shot.height) if shot.getpixel((640, y)) != ground]
        cut.append(shot.crop((0, 0, shot.width, min(shot.height, rows[-1] + 32))))
    picture = Image.new("RGB", (cut[0].width, sum(s.height for s in cut)))
    y = 0
    for shot in cut:
        picture.paste(shot, (0, y))
        y += shot.height
    picture.quantize(128, dither=Image.Dither.NONE).save(HERE / "png" / f"{name}.png", optimize=True)


def main():
    with tempfile.TemporaryDirectory() as tmp, ThreadPoolExecutor(6) as pool:
        list(pool.map(lambda p: draw(sys.argv[1], tmp, *p), PAGES.items()))


if __name__ == "__main__":
    main()
