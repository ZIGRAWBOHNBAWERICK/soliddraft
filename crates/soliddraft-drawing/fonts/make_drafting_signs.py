#!/usr/bin/env python3
"""Builds DraftingSigns.ttf: the drafting signs Inter lacks, taken from Noto's symbol fonts,
with the diameter sign drawn as Inter's slashed O.

    uv run --with fonttools==4.60.1 python make_drafting_signs.py DraftingSigns.ttf

It reads the Noto fonts (SIL Open Font License 1.1) from the folder given as the second
argument, or /usr/share/fonts/noto. A sign the app comes to write and neither font has is
added to `PARTS` here and the font built again; ci/test_glyphs.py names it.
"""
import os
import sys
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont
noto = (sys.argv[2] if len(sys.argv) > 2 else '/usr/share/fonts/noto') + '/'
# Which source gives which sign.
PARTS = [('NotoSansSymbols-Regular.ttf', '\u2334\u2335\u2312\u2313\u232d\u232f\u2330\u23e5\u23e4\u2314\u2331\u2332\u2333'),
         ('NotoSansMath-Regular.ttf', '\u21a7\u22a5\u2225\u2220\u2229\u2514\u2228'),
         ('NotoSansSymbols2-Regular.ttf', '\u2316\u25ce\u2715')]
order, glyphs, metrics, cmap = ['.notdef'], {}, {}, {}
notices = []
first = TTFont(noto + PARTS[0][0])
# The diameter sign is Inter's slashed O, at capital height as a drawing writes it;
# Noto's is the small mathematical sign.
inter = TTFont(os.path.join(os.path.dirname(os.path.abspath(__file__)), 'Inter-Regular.ttf'))
scale = first['head'].unitsPerEm / inter['head'].unitsPerEm
source, record = inter.getBestCmap()[0xD8], DecomposingRecordingPen(inter.getGlyphSet())
inter.getGlyphSet()[source].draw(record)
pen = TTGlyphPen(None)
record.replay(TransformPen(pen, (scale, 0, 0, scale, 0, 0)))
glyphs['uni2300'], metrics['uni2300'] = pen.glyph(), tuple(round(v * scale) for v in inter['hmtx'][source])
order.append('uni2300')
cmap[0x2300] = 'uni2300'
for name, chars in PARTS:
    font = TTFont(noto + name)
    assert font['head'].unitsPerEm == first['head'].unitsPerEm
    shapes, best = font.getGlyphSet(), font.getBestCmap()
    notices.append('%s: %s' % (name, font['name'].getDebugName(0)))
    for c in ['.notdef'] + list(chars):
        source = '.notdef' if c == '.notdef' else best[ord(c)]
        target = '.notdef' if c == '.notdef' else 'uni%04X' % ord(c)
        if target in glyphs:
            continue
        record = DecomposingRecordingPen(shapes)
        shapes[source].draw(record)
        pen = TTGlyphPen(None)
        record.replay(pen)
        glyphs[target] = pen.glyph()
        metrics[target] = font['hmtx'][source]
        if c != '.notdef':
            order.append(target)
            cmap[ord(c)] = target
fb = FontBuilder(first['head'].unitsPerEm, isTTF=True)
fb.setupGlyphOrder(order)
fb.setupCharacterMap(cmap)
fb.setupGlyf(glyphs)
table = fb.font['glyf']
fb.setupHorizontalMetrics({g: (metrics[g][0], getattr(table[g], 'xMin', 0)) for g in order})
hhea, os2 = first['hhea'], first['OS/2']
fb.setupHorizontalHeader(ascent=hhea.ascent, descent=hhea.descent)
fb.setupNameTable({
    'familyName': 'SolidDraft Signs', 'styleName': 'Regular', 'psName': 'SolidDraftSigns-Regular',
    'copyright': '; '.join(sorted({n.split(': ', 1)[1] for n in notices})),
    'licenseDescription': 'This Font Software is licensed under the SIL Open Font License, Version 1.1.',
    'licenseInfoURL': 'https://openfontlicense.org',
})
fb.setupOS2(sTypoAscender=os2.sTypoAscender, sTypoDescender=os2.sTypoDescender, usWinAscent=os2.usWinAscent,
            usWinDescent=os2.usWinDescent, sCapHeight=os2.sCapHeight)
fb.setupPost(keepGlyphNames=False)
fb.font['head'].created = fb.font['head'].modified = 0
fb.font.recalcTimestamp = False
out = sys.argv[1]
fb.save(out)
check = TTFont(out)
print('glyphs', len(check.getGlyphOrder()), 'missing', [c for _, chars in PARTS for c in chars if ord(c) not in check.getBestCmap()])
print('\n'.join(notices))
