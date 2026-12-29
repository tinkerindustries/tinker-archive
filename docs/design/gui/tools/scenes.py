"""Every mockup as data. Each scene is a set of AppWindow properties, plus "size".

The app fills the same properties from the engine, so a scene is also an example of what
the view model must produce for that state.
"""

NO_LABEL = {
    "title-stem": "", "title-ext": "", "facts": "", "mark": 0, "dest-lead": "", "dest-parent": "",
    "dest-leaf": "", "dest-note": "", "note-action": "", "change-text": "", "primary": "", "primary-quiet": False,
    "secondary": "", "clear-text": "", "progress": -1, "unknown": False, "spoken": "",
}


def label(stem="Iceland trip", ext=".zip", **over):
    return {**NO_LABEL, "title-stem": stem, "title-ext": ext, **over}


def row(stem, ext="", kind="file", size="", modified="", depth=0, **over):
    base = {
        "id": 0, "stem": stem, "ext": ext, "location": "", "detail": "", "depth": depth, "kind": kind,
        "open": False, "tick": 0, "flag": "none", "size": size, "modified": modified,
        "spoken": f"{stem}{ext}, {size}",
    }
    return {**base, **over}


def archive(stem, ext, detail, goes_to, state=0, progress=0.0):
    return {"id": 0, "stem": stem, "ext": ext, "detail": detail, "goes-to": goes_to, "state": state, "progress": progress}


IDLE = dict(facts="ZIP, 1,284 files, 3.2 GB unpacked", **{
    "dest-lead": "Extract to", "dest-parent": "Downloads", "dest-leaf": "Iceland trip",
    "change-text": "Change…", "primary": "Extract all"})

TREE = [
    row("Day 1 - Reykjavik", kind="folder", size="412 MB", modified="14 Jun 2026 21:40"),
    row("Day 2 - Golden Circle", kind="folder", size="988 MB", modified="15 Jun 2026 22:12", open=True),
    row("Geysir", kind="folder", size="301 MB", modified="15 Jun 2026 14:03", depth=1),
    row("Gullfoss from the lower path, long exposure, second attempt after the rain stopped", ".jpg", "image", "14.2 MB", "15 Jun 2026 16:20", 1),
    row("Gullfoss panorama", ".jpg", "image", "22.8 MB", "15 Jun 2026 16:31", 1),
    row("Thingvellir drone", ".mp4", "video", "640 MB", "15 Jun 2026 11:52", 1),
    row("Day 3 - Vik", kind="folder", size="1.4 GB", modified="16 Jun 2026 23:05"),
    row("Budget", ".xlsx", "file", "48 KB", "2 Jul 2026 09:14"),
    row("Itinerary", ".pdf", "text", "1.1 MB", "3 May 2026 18:27"),
    row("Packing list", ".txt", "text", "2 KB", "30 Apr 2026 08:02"),
    row("route", ".gpx", "code", "316 KB", "17 Jun 2026 10:45"),
    row("Voice notes", ".m4a", "audio", "9.7 MB", "16 Jun 2026 20:18"),
]


D = "18 Nov 2026 14:06"
SOURCE = [
    row("tinker-tools-4.2.0", kind="folder", size="74 MB", modified=D, open=True),
    row("benches", kind="folder", size="1.2 MB", modified=D, depth=1),
    row("crates", kind="folder", size="58 MB", modified=D, depth=1, open=True),
    row("core", kind="folder", size="31 MB", modified=D, depth=2),
    row("fixtures", kind="folder", size="24 MB", modified=D, depth=2, open=True),
    row("large-table", ".csv", "text", "18.1 MB", D, 3),
    row("nested", ".zip", "archive", "3.0 MB", D, 3),
    row("tone-440hz", ".wav", "audio", "2.6 MB", D, 3),
    row("macros", kind="folder", size="640 KB", modified=D, depth=2),
    row("viewer", kind="folder", size="2.4 MB", modified=D, depth=2),
    row("docs", kind="folder", size="13 MB", modified=D, depth=1, open=True),
    row("architecture", ".md", "text", "22 KB", D, 2),
    row("overview", ".png", "image", "1.8 MB", D, 2),
    row("walkthrough", ".mp4", "video", "11.0 MB", D, 2),
    row("scripts", kind="folder", size="96 KB", modified=D, depth=1),
    row("Cargo", ".toml", "code", "4 KB", D, 1),
    row("CHANGELOG", ".md", "text", "61 KB", D, 1),
    row("latest", kind="link", depth=1, detail="link to docs/architecture.md"),
    row("LICENSE", "", "file", "1 KB", D, 1),
    row("README", ".md", "text", "7 KB", D, 1),
]


def with_ticks(rows, ticks):
    return [{**r, "tick": ticks.get(i, 0)} for i, r in enumerate(rows)]


LANDED = {"dest-lead": "Files are in", "dest-parent": "Downloads", "dest-leaf": "Iceland trip"}
WIDE = (720, 540)

SCENES = {
    "01-empty": {"size": (560, 400), "view": "empty", "show-focus": 1},
    "02-drop": {"size": (560, 400), "view": "empty", "dropping": True, "drop-text": "Open Iceland trip.zip"},
    "03-archive": {"size": WIDE, "view": "archive", "label": label(**IDLE), "rows": TREE, "current": -1, "show-focus": 1},
    "03b-name-taken": {
        "size": WIDE, "view": "archive", "rows": TREE,
        "label": label(**{**IDLE, "dest-leaf": "Iceland trip (1)", "dest-note": "A new folder, because Iceland trip is already there.",
                          "note-action": "Use that one"})},
    "04-selection": {
        "size": WIDE, "view": "archive", "ticks-on": True, "current": 5,
        "label": label(**{**IDLE, "facts": "2 items selected, 663 MB.", "clear-text": "Clear",
                          "primary": "Extract 2 items"}),
        "rows": with_ticks(TREE, {1: 1, 4: 2, 5: 2})},
    "05-search": {
        "size": WIDE, "view": "archive", "query": "gull", "found-text": "4 found", "show-focus": 2,
        "label": label(**IDLE),
        "rows": [
            row("Gullfoss from the lower path, long exposure, second attempt after the rain stopped", ".jpg", "image", "14.2 MB", location="Day 2 - Golden Circle"),
            row("Gullfoss panorama", ".jpg", "image", "22.8 MB", location="Day 2 - Golden Circle"),
            row("gull on harbour wall", ".jpg", "image", "8.4 MB", location="Day 1 - Reykjavik › Harbour"),
            row("seagulls", ".wav", "audio", "31.0 MB", location="Day 3 - Vik › Sound"),
        ]},
    "06-reading": {
        "size": WIDE, "view": "archive",
        "label": label("server-backup-2026-12-01", ".tar.gz", facts="Reading, 41,200 files so far", progress=0.38,
                       spoken="38 percent read", **{
                           "dest-lead": "Extract to", "dest-parent": "D:  ›  Backups", "dest-leaf": "server-backup-2026-12-01",
                           "change-text": "Change…", "primary": "Extract all",
                           "dest-note": "You don’t have to wait for the list"}),
        "rows": [
            row("etc", kind="folder", size="6.1 MB", modified="1 Dec 2026 02:00"),
            row("home", kind="folder", size="18.4 GB", modified="1 Dec 2026 02:04"),
            row("srv", kind="folder", size="2.2 GB", modified="30 Nov 2026 23:58"),
            row("current", kind="link", detail="link to srv/releases/418", modified="", size=""),
            row("manifest", ".json", "code", "88 KB", "1 Dec 2026 02:00"),
        ]},
    "07-extracting": {
        "size": WIDE, "view": "archive", "rows": TREE,
        "label": label(facts="412 of 1,284 files, about 20 seconds left", progress=0.36, spoken="36 percent", **{
            "dest-lead": "Extracting to", "dest-parent": "Downloads", "dest-leaf": "Iceland trip",
            "primary": "Cancel", "primary-quiet": True})},
    "08-finished": {
        "size": WIDE, "view": "archive", "rows": TREE, "show-focus": 1,
        "label": label(facts="Extracted 1,284 files", mark=1, progress=1.0, spoken="Finished", **LANDED,
                       **{"primary": "Show in Explorer"})},
    "09-cancelled": {
        "size": WIDE, "view": "archive", "rows": TREE,
        "label": label(facts="Cancelled after 412 of 1,284 files", mark=3, **{
            "dest-lead": "What was extracted is in", "dest-parent": "Downloads", "dest-leaf": "Iceland trip",
            "primary": "Extract all", "secondary": "Delete those files"})},
    "10-partly-failed": {
        "size": WIDE, "view": "archive", "dates": False,
        "label": label(facts="Extracted 1,281 of 1,284 files. 3 have problems.", mark=2, progress=1.0, spoken="Finished with problems",
                       **LANDED, **{"primary": "Show in Explorer", "secondary": "Back to contents"}),
        "rows": [
            row("Thingvellir drone", ".mp4", "video", "640 MB", flag="failed", detail="Damaged. The data doesn’t match its checksum"),
            row("Voice notes", ".m4a", "audio", "9.7 MB", flag="failed", detail="Uses a compression method this app can’t read (PPMd)"),
            row("hosts", "", "file", "1 KB", flag="blocked", detail="Blocked. It tried to write outside the folder"),
        ]},
    "11-password": {
        "size": WIDE, "view": "archive", "sheet": "password", "sheet-heading": "This archive needs a password",
        "sheet-body": "You can see the file names, but the files are locked.", "show-focus": 3,
        "label": label("taxes-2025", ".7z", facts="7z, 38 files, 112 MB unpacked, locked", **{
            "dest-lead": "Extract to", "dest-parent": "Documents", "dest-leaf": "taxes-2025", "primary": "Extract all",
            "change-text": "Change…"}),
        "rows": [
            row("Receipts", kind="folder", size="96 MB", modified="9 Jan 2026 19:22"),
            row("Accountant letter", ".pdf", "text", "2.4 MB", "11 Jan 2026 10:05", flag="locked"),
            row("Return, final", ".pdf", "text", "5.0 MB", "28 Jan 2026 16:48", flag="locked"),
            row("Return, draft 2", ".pdf", "text", "4.9 MB", "21 Jan 2026 12:30", flag="locked"),
            row("Workings", ".xlsx", "file", "3.1 MB", "21 Jan 2026 12:11", flag="locked"),
        ]},
    "12-wrong-password": {
        "size": (560, 440), "view": "batch", "sheet": "password", "sheet-heading": "“taxes-2025.7z” needs a password",
        "sheet-wrong": True, "sheet-several": True, "show-focus": 3,
        "label": label("3 archives", "", facts="Extracting 2 of 3", progress=0.52, spoken="52 percent", **{
            "dest-lead": "Extracting to", "dest-parent": "The folder each archive is in", "primary": "Cancel", "primary-quiet": True}),
        "archives": [
            archive("Iceland trip", ".zip", "Extracted 1,284 files", "Downloads › Iceland trip", 2),
            archive("taxes-2025", ".7z", "Needs a password", "Downloads › taxes-2025", 3),
            archive("fonts", ".rar", "21 of 60 files", "Downloads › fonts", 1, 0.35)]},
    "13-conflict": {
        "size": WIDE, "view": "archive", "rows": TREE, "sheet": "conflict", "sheet-heading": "12 files are already in Iceland trip",
        "sheet-body": "Your answer applies to all of them. The other 1,272 files aren’t affected.",
        "sheet-example": "Budget (1).xlsx", "sheet-cancel": "Cancel", "show-focus": 3,
        "label": label(**IDLE)},
    "14-batch": {
        "size": WIDE, "view": "batch",
        "label": label("4 archives", "", facts="4,102 files, 5.9 GB unpacked", **{
            "dest-lead": "Extract to", "dest-parent": "The folder each archive is in", "change-text": "Change…", "primary": "Extract all"}),
        "archives": [
            archive("Iceland trip", ".zip", "1,284 files, 3.2 GB unpacked", "Downloads › Iceland trip"),
            archive("taxes-2025", ".7z", "Needs a password", "Downloads › taxes-2025", 3),
            archive("site-export", ".tar.gz", "2,780 files, 2.6 GB unpacked", "Downloads › site-export (1)"),
            archive("backup.part1", ".rar", "Part 3 is missing. Put backup.part3.rar in the same folder", "", 4)]},
    "15-corrupt": {
        "size": WIDE, "view": "message",
        "label": label("Iceland trip", ".zip", facts="Can’t be opened", mark=3, **{"primary": "Open another…", "primary-quiet": True}),
        "message-heading": "This archive is damaged",
        "message-body": "The list of files at the end of the archive is missing. This usually means the download stopped early.",
        "message-hint": "Downloading it again is the most likely fix. The file is 1.4 GB on this computer; compare that with the size on the website."},
    "16-damaged-part-way": {
        "size": WIDE, "view": "archive", "rows": TREE[:6],
        "label": label("site-export", ".tar.gz", facts="Damaged after 812 files. Those can still be extracted.", mark=2, **{
            "dest-lead": "Extract to", "dest-parent": "Downloads", "dest-leaf": "site-export", "change-text": "Change…",
            "primary": "Extract 812 files"})},
    "17-unsupported": {
        "size": (560, 400), "view": "message",
        "label": label("ubuntu-26.04", ".iso", facts="Can’t be opened", mark=3, **{"primary": "Open another…", "primary-quiet": True}),
        "message-heading": "This isn’t an archive Tinker Archive can read",
        "message-body": "It looks like a disc image (ISO). Tinker Archive reads ZIP, 7z, RAR, tar and gzip."},
    "18-unsafe": {
        "size": WIDE, "view": "archive",
        "label": label("theme-pack", ".zip", facts="ZIP, 9 files, 4.1 MB unpacked. 2 unsafe items won’t be extracted.", mark=2, **{
            "dest-lead": "Extract to", "dest-parent": "Downloads", "dest-leaf": "theme-pack", "change-text": "Change…", "primary": "Extract 7 files"}),
        "rows": [
            row("theme", kind="folder", size="3.9 MB", modified="4 Mar 2026 11:20", open=True),
            row("colours", ".json", "code", "12 KB", "4 Mar 2026 11:18", 1),
            row("preview", ".png", "image", "2.2 MB", "4 Mar 2026 11:20", 1),
            row("readme", ".txt", "text", "3 KB", "4 Mar 2026 11:02"),
            row("..\\..\\Startup\\update", ".exe", "file", "180 KB", "", flag="blocked", detail="Would be written outside the folder"),
            row("CON", ".txt", "text", "1 KB", "", flag="blocked", detail="Reserved name on Windows"),
        ]},
    "19-limit": {
        "size": WIDE, "view": "archive", "rows": [row("0", ".zip", "archive", "4.3 GB", "1 Jan 2020 00:00")], "sheet": "notice", "show-focus": 0,
        "sheet-heading": "Stopped: this unpacks to far more than expected",
        "sheet-body": "42 KB of archive had already become 1 GB of files. Archives like this are often made to fill up a disk. Continue only if you trust where it came from.",
        "sheet-other": "Continue anyway", "sheet-confirm": "Delete the files",
        "label": label("invoice", ".zip", facts="Stopped after 3 files", mark=3, **{
            "dest-lead": "What was extracted is in", "dest-parent": "Downloads", "dest-leaf": "invoice"})},
    "20-disk-space": {
        "size": WIDE, "view": "archive", "rows": TREE, "sheet": "notice", "show-focus": 3,
        "sheet-heading": "Not enough space on Data (D:)",
        "sheet-body": "These files need 3.2 GB and there is 1.1 GB free.",
        "sheet-confirm": "Choose another folder…", "sheet-other": "Try anyway", "sheet-cancel": "Cancel",
        "label": label(**{**IDLE, "dest-parent": "D:  ›  Photos"})},
    "21-disk-full": {
        "size": WIDE, "view": "archive", "rows": TREE,
        "label": label(facts="Stopped: Data (D:) is full. 806 of 1,284 files extracted.", mark=3, progress=0.63, spoken="Stopped at 63 percent", **{
            "dest-lead": "What was extracted is in", "dest-parent": "D:  ›  Photos", "dest-leaf": "Iceland trip",
            "primary": "Try again", "secondary": "Delete those files"})},
    "22-small-window": {
        "size": (400, 320), "view": "archive", "rows": TREE, "label": label(**IDLE)},
    "23-large-window": {
        "size": (1280, 760), "view": "archive", "rows": SOURCE, "current": 6,
        "label": label("tinker-tools-4.2.0", ".tar.gz", facts="tar.gz, 3,918 files, 74 MB unpacked", **{
            "dest-lead": "Extract to", "dest-parent": "D:  ›  Source", "dest-leaf": "tinker-tools-4.2.0",
            "change-text": "Change…", "primary": "Extract all"})},
    "24-names": {
        "size": WIDE, "view": "archive", "current": 1,
        "label": label("Delivery of the complete and final photographic archive for the Reykjavik office, revised", ".tar.gz",
                       facts="tar.gz, 9 files, 61 MB unpacked", **{
                           "dest-lead": "Extract to", "dest-parent": "…  ›  2026  ›  Incoming",
                           "dest-leaf": "Delivery of the complete and final photographic archive for the Reykjavik office, revised",
                           "change-text": "Change…", "primary": "Extract all"}),
        "rows": [
            row("تقرير المبيعات السنوي", ".pdf", "text", "2.4 MB", "11 Jan 2026 10:05"),
            row("חשבונית מס 2026", ".docx", "text", "88 KB", "12 Jan 2026 09:41"),
            row("夏祭りの写真と動画のまとめ", ".zip", "archive", "31.0 MB", "3 Aug 2026 20:15"),
            row("Übergrößenträger Prüfbericht", ".xlsx", "file", "412 KB", "7 Feb 2026 13:00"),
            row("invoice\ufffdfdp", ".exe", "file", "190 KB", "2 Feb 2026 04:44", detail="Name has hidden characters"),
            row("node_modules", kind="folder", size="12.8 MB", modified="7 Feb 2026 13:00", open=True),
            row("a-package-with-an-extremely-long-generated-name-3f9c2b7d8e1a4c5b9d0e6f7a8b1c2d3e4f5a6b7c8d9e0f1a2b3c4d5e6f7a8b9c", ".min.js", "code", "1.2 MB", "7 Feb 2026 13:00", 1),
        ]},
    "25-shell-progress": {
        "size": (440, 150), "view": "job",
        "label": label(facts="412 of 1,284 files, about 20 seconds left", progress=0.36, spoken="36 percent", **{
            "dest-lead": "Extracting to", "dest-parent": "Downloads", "dest-leaf": "Iceland trip", "primary": "Cancel", "primary-quiet": True})},
    "26-shell-conflict": {
        "size": (440, 460), "view": "job", "sheet": "conflict", "show-focus": 3,
        "sheet-heading": "“Budget.xlsx” is already in Downloads", "sheet-body": "Your answer applies to every file that is already there.",
        "sheet-example": "Budget (1).xlsx",
        "label": label(facts="Waiting for your answer", progress=0.36, spoken="Paused at 36 percent", **{
            "dest-lead": "Extracting to", "dest-parent": "Downloads", "primary": "Cancel", "primary-quiet": True})},
    "30-small-window-two-buttons": {
        "size": (400, 320), "view": "archive", "rows": TREE,
        "label": label(facts="Stopped: Data (D:) is full. 806 of 1,284 files extracted.", mark=3, progress=0.63, spoken="Stopped at 63 percent", **{
            "dest-lead": "What was extracted is in", "dest-parent": "D:  ›  Photos", "dest-leaf": "Iceland trip",
            "primary": "Try again", "secondary": "Delete those files"})},
    "27-settings": {"size": WIDE, "view": "archive", "rows": TREE, "sheet": "settings", "label": label(**IDLE)},
    "29-small-window-sheet": {
        "size": (400, 320), "view": "archive", "rows": TREE, "sheet": "conflict", "sheet-heading": "12 files are already in Iceland trip",
        "sheet-body": "Your answer applies to all of them. The other 1,272 files aren’t affected.",
        "sheet-example": "Budget (1).xlsx", "sheet-cancel": "Cancel", "show-focus": 3, "label": label(**IDLE)},
    # Phase 7, docs/design/packaging.md, section 5.
    "31-settings-explorer": {
        "folder": "../packaging/png", "size": (720, 720), "view": "archive", "rows": TREE, "sheet": "settings", "label": label(**IDLE),
        "shell-heading": "In Explorer", "shell-open": True, "shell-here": True, "shell-folder": False, "shell-defaults": True,
        "shell-note": "Windows 11 shows these under Show more options."},
    "32-settings-linux": {
        "folder": "../packaging/png", "size": (720, 720), "view": "archive", "rows": TREE, "sheet": "settings", "label": label(**IDLE),
        "fixed-folder": "Unpacked", "finder": "the file manager", "shell-heading": "In the file manager", "shell-here": True, "shell-folder": True,
        "shell-note": "Added to Files and Dolphin. In Files they are under Scripts."},
    "28-about": {"size": WIDE, "view": "archive", "rows": TREE, "sheet": "about", "label": label(**IDLE)},
}
