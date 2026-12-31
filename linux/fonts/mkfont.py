"""mkfont.py OUTFOLDER FONTFOLDER   our own simple drawings of the icon characters renium-shell takes from Windows' "Segoe MDL2 Assets".
For Wine, which has no such font: same places and sizes, other shapes. Nothing is copied from Microsoft's font."""
import math, sys
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
E, W = 2048, 128  # the em box, y up; W is one pixel at 16 px
def line(*pts, w=W):
    out = []
    for (x0, y0), (x1, y1) in zip(pts, pts[1:]):
        d = math.hypot(x1 - x0, y1 - y0); ux, uy = (x1 - x0) / d * w / 2, (y1 - y0) / d * w / 2
        x0, y0, x1, y1 = x0 - ux, y0 - uy, x1 + ux, y1 + uy
        out.append([(x0 - uy, y0 + ux), (x1 - uy, y1 + ux), (x1 + uy, y1 - ux), (x0 + uy, y0 - ux)])
    return out
def box(l, b, r, t, w=W): return [[(l, b), (l, t), (r, t), (r, b)], [(l + w, b + w), (r - w, b + w), (r - w, t - w), (l + w, t - w)]]
def disc(x, y, r, n=28): return [(x + r * math.cos(-2 * math.pi * i / n), y + r * math.sin(-2 * math.pi * i / n)) for i in range(n)]
def ring(x, y, r, w=W): return [disc(x, y, r), disc(x, y, r - w)[::-1]]
def arc(x, y, r, a, b, w=W, n=20):
    p = [math.radians(a + (b - a) * i / n) for i in range(n + 1)]
    return [[(x + r * math.cos(t), y + r * math.sin(t)) for t in p] + [(x + (r - w) * math.cos(t), y + (r - w) * math.sin(t)) for t in p[::-1]]]
def fill(*pts): return [list(pts)]
C = 1024; T = 205  # T: one pixel at the caption buttons' 10 px
lens = ring(1200, 1200, 560) + line((790, 790), (256, 256))
G = {
    0x20: [],  # a line in a font without a space is not drawn at all
    0xe921: fill((0, C - T // 2), (0, C + T // 2), (E, C + T // 2), (E, C - T // 2)),
    0xe922: box(0, 0, E, E, T), 0xe923: box(0, 0, 1638, 1638, T) + fill((410, 1638), (410, E), (E, E), (E, 410), (1638, 410), (1638, 615), (1843, 615), (1843, 1843), (615, 1843), (615, 1638)),
    0xe8bb: line((100, 100), (1948, 1948), w=150) + line((100, 1948), (1948, 100), w=150),
    0xe711: line((256, 256), (1792, 1792)) + line((256, 1792), (1792, 256)),
    0xe70d: line((320, 1344), (C, 640), (1728, 1344)), 0xe70e: line((320, 704), (C, 1408), (1728, 704)), 0xe76c: line((704, 320), (1408, C), (704, 1728)), 0xe72b: line((1792, C), (256, C)) + line((896, 1664), (256, C), (896, 384)),
    0xe718: box(704, 896, 1344, 1792) + line((512, 896), (1536, 896)) + line((C, 896), (C, 192)),
    0xe8a5: box(384, 128, 1664, 1920) + line((704, 1408), (1344, 1408)) + line((704, C), (1344, C)) + line((704, 640), (1344, 640)),
    0xe721: lens, 0xe713: ring(C, C, 640) + ring(C, C, 256) + [q for i in range(8) for q in line(*[(C + r * math.cos(math.pi * i / 4), C + r * math.sin(math.pi * i / 4)) for r in (640, 860)], w=256)],
    0xe712: [disc(x, C, 150) for x in (384, C, 1664)], 0xe700: line((192, 1536), (1856, 1536)) + line((192, C), (1856, C)) + line((192, 512), (1856, 512)),
    0xe77b: ring(C, 1344, 448) + arc(C, 128, 768, 0, 180), 0xe716: ring(768, 1344, 384) + arc(768, 256, 576, 0, 180) + ring(1472, 1216, 288) + arc(1472, 320, 448, 0, 90),
    0xe72c: arc(C, C, 768, 40, 330) + fill((1856, 1800), (1856, 1180), (1240, 1180)), 0xe81c: ring(C, C, 832) + line((C, 1536), (C, C), (1408, C)), 0xe823: ring(C, C, 832) + line((C, 1536), (C, C), (1408, C)),
    0xe80a: [r for x in (256, 1152) for y in (256, 1152) for r in box(x, y, x + 640, y + 640)], 0xe946: ring(C, C, 832) + line((C, 1152), (C, 576)) + [disc(C, 1440, 90)],
    0xe767: fill((192, 704), (192, 1344), (576, 1344), (1088, 1792), (1088, 256), (576, 704)) + arc(1088, C, 512, -45, 45) + arc(1088, C, 800, -45, 45),
    0xe768: fill((512, 256), (512, 1792), (1728, C)), 0xe71a: fill((384, 384), (384, 1664), (1664, 1664), (1664, 384)), 0xe71c: line((256, 1664), (1792, 1664)) + line((512, 1152), (1536, 1152)) + line((832, 640), (1216, 640)),
    0xe7ba: line((C, 1856), (128, 256), (1920, 256), (C, 1856)) + line((C, 1280), (C, 768)) + [disc(C, 512, 90)],
}
for c in (0xe719, 0xe8a4, 0xe8cb, 0xe8fd, 0xe91b, 0xe9e9, 0xea80, 0xeb9f, 0xf0e2, 0xf158): G[c] = box(320, 320, 1728, 1728) + line((320, 1728), (1728, 320), w=64)
arrow = line((1728, 1536), (1728, 896), (320, 896)) + line((768, 1344), (320, 896), (768, 448))
def build(out, family, glyphs):
    names = [".notdef"] + [f"u{c:04X}" for c in glyphs]; made = {}
    for n, shape in zip(names, [box(256, 0, 1792, 1536)] + list(glyphs.values())):
        pen = TTGlyphPen(None)
        for ring_ in shape:
            pen.moveTo(tuple(map(round, ring_[0]))); [pen.lineTo(tuple(map(round, q))) for q in ring_[1:]]; pen.closePath()
        made[n] = pen.glyph()
    f = FontBuilder(E, isTTF=True); f.setupGlyphOrder(names); f.setupCharacterMap({c: f"u{c:04X}" for c in glyphs}); f.setupGlyf(made)
    f.setupHorizontalMetrics({n: (E, getattr(made[n], "xMin", 0)) for n in names}); f.setupHorizontalHeader(ascent=E, descent=0)
    f.setupNameTable(dict(familyName=family, styleName="Regular", fullName=family, uniqueFontIdentifier="Renium " + family, psName=family.replace(" ", ""), version="Version 1.0"))
    f.setupOS2(sTypoAscender=E, sTypoDescender=0, usWinAscent=E, usWinDescent=0); f.setupPost(); f.save(out)
build(sys.argv[1] + "/renium-icons.ttf", "Segoe MDL2 Assets", G)
# Wine takes missing signs from Noto's symbol fonts (free, from Debian's fonts-noto-core); the return arrow of the command bar's hint is in neither.
from fontTools.ttLib import TTFont
N = sys.argv[2] + "/truetype/noto/"
f = TTFont(N + "NotoSansSymbols-Regular.ttf"); k = f["head"].unitsPerEm / E; pen = TTGlyphPen(None)
for r in arrow: pen.moveTo((round(r[0][0] * k), round(r[0][1] * k))); [pen.lineTo((round(x * k), round(y * k))) for x, y in r[1:]]; pen.closePath()
f["glyf"]["return"] = pen.glyph(); f["hmtx"]["return"] = (round(E * k), 0); [t.cmap.__setitem__(0x21b5, "return") for t in f["cmap"].tables if t.isUnicode()]
f.save(sys.argv[1] + "/symbols.ttf"); TTFont(N + "NotoSansSymbols2-Regular.ttf").save(sys.argv[1] + "/symbols2.ttf")
# Mathematics with the arrows, and the lines and blocks people draw tables with.
from fontTools import subset
for name, a, b in (("Math", 0x2190, 0x2400), ("Mono", 0x2500, 0x2600)):
    o = subset.Options(); o.layout_features = []; f = TTFont(f"{N}NotoSans{name}-Regular.ttf"); s = subset.Subsetter(o); s.populate(unicodes=range(a, b)); s.subset(f); f.save(f"{sys.argv[1]}/{name.lower()}.ttf")
# For a desktop without a font for them: Chinese and Japanese, all signs in 4 MB, and the Korean letters it lacks, under a name no desktop has.
import shutil
shutil.copyfile(sys.argv[2] + "/truetype/droid/DroidSansFallbackFull.ttf", sys.argv[1] + "/cjk.ttf")
o = subset.Options(); o.layout_features = []; o.hinting = False; o.desubroutinize = True
f = TTFont(sys.argv[2] + "/opentype/noto/NotoSansCJK-Regular.ttc", fontNumber=1); s = subset.Subsetter(o); s.populate(unicodes=[*range(0x3131, 0x318f), *range(0xac00, 0xd7a4)]); s.subset(f)
for r in f["name"].names:
    if r.nameID in (1, 3, 4, 6, 16): r.string = "ReniumHangul" if r.nameID == 6 else "Renium Hangul"
f.save(sys.argv[1] + "/hangul.ttf")
