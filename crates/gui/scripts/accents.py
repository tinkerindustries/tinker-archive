#!/usr/bin/env python3
"""Puts the accents of d, f, h, k and t at the top of the letter, in the font files given.

    pip install fonttools
    python3 crates/gui/scripts/accents.py crates/gui/ui/fonts/*.ttf

In Atkinson Hyperlegible Next they float well above the first four and run through the fifth. A letter such as U+1E0B
has no shape of its own in the font, so it is drawn from its parts, with these anchors. Run this on the files from
https://github.com/googlefonts/atkinson-hyperlegible-next after an update. A second run changes nothing.
"""

import sys

from fontTools.pens.boundsPen import BoundsPen
from fontTools.ttLib import TTFont

LETTERS = "dfhkt"
NOTE = "; accents of d f h k t moved for Tinker Archive"
MARK_TO_BASE = 4
EXTENSION = 9


def subtables(font):
    for lookup in font["GPOS"].table.LookupList.Lookup:
        for table in lookup.SubTable:
            if table.LookupType == EXTENSION:
                table = table.ExtSubTable
            if table.LookupType == MARK_TO_BASE:
                yield table


def correct(path):
    font = TTFont(path, recalcTimestamp=False)
    glyphs = font.getGlyphSet()
    acute = font.getBestCmap()[0x301]
    moved = 0
    for table in subtables(font):
        marks = dict(zip(table.MarkCoverage.glyphs, table.MarkArray.MarkRecord))
        if acute not in marks:
            continue
        above = marks[acute].Class
        for letter, record in zip(table.BaseCoverage.glyphs, table.BaseArray.BaseRecord):
            anchor = record.BaseAnchor[above]
            if letter not in LETTERS or anchor is None:
                continue
            pen = BoundsPen(glyphs)
            glyphs[letter].draw(pen)
            top = round(pen.bounds[3])
            moved += anchor.YCoordinate != top
            anchor.YCoordinate = top
    if moved:
        for name in font["name"].names:
            if name.nameID == 5 and NOTE not in name.toUnicode():
                name.string = name.toUnicode() + NOTE
        font.save(path)
    print(f"{path}: {moved} moved")


for path in sys.argv[1:]:
    correct(path)
