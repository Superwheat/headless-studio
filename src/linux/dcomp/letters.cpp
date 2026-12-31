// Text for renium-shell under Wine: a font for every sign, and letters put together as their script wants it. Built into dcomp.dll.
#define NOMINMAX
#include <windows.h>
#include <dwrite_3.h>
#include <algorithm>
#include <map>
#include <vector>
#include <hb-ot.h>
typedef void *P;
void patch(P object, int slot, P with);  // dcomp.cpp

// Wine's DirectWrite names a font or two for the signs of each script and none for emoji. Where those are missing, as on every Mac, the sign was an empty box. Now emoji come from Studio's own font, which the starter puts among Wine's, and for the rest any font that has the sign will do.
typedef HRESULT (WINAPI *Map)(IDWriteFontFallback *, IDWriteTextAnalysisSource *, UINT32, UINT32, IDWriteFontCollection *, const WCHAR *, DWRITE_FONT_WEIGHT, DWRITE_FONT_STYLE, DWRITE_FONT_STRETCH, UINT32 *, IDWriteFont **, FLOAT *);
static Map wineMap;
static IDWriteFontCollection *installed;
// Almost black in that font, so gone on a dark background: these stay letters, in the colour of the text.
static bool ink(UINT32 c) {
    static const UINT32 all[] = {0xA9, 0xAE, 0x2122, 0x25AA, 0x25FC, 0x25FE, 0x2660, 0x2663, 0x2714, 0x2716, 0x2734, 0x2795, 0x2796, 0x2797, 0x27B0, 0x3030, 0x1F4B2, 0x1F4DE, 0x1F519, 0x1F51A, 0x1F51B, 0x1F51C, 0x1F51D, 0x1F576};
    return std::binary_search(std::begin(all), std::end(all), c);
}
struct Text {
    const WCHAR *t; UINT32 n;
    // The sign at i; `next` is where the one after it starts.
    UINT32 at(UINT32 i, UINT32 *next) const {
        UINT32 c = i < n ? t[i] : 0; *next = i + 1;
        if (c >> 10 == 0x36 && i + 1 < n) { *next = i + 2; c = 0x10000 + ((c & 0x3FF) << 10) + (t[i + 1] & 0x3FF); }
        return c;
    }
    // Drawn as a picture: Unicode's Emoji_Presentation, or because U+FE0F asks for it.
    bool picture(UINT32 i) const {
        static const WCHAR both[] = {0x231A, 0x231B, 0x23E9, 0x23EC, 0x23F0, 0x23F0, 0x23F3, 0x23F3, 0x25FD, 0x25FE, 0x2614, 0x2615, 0x2648, 0x2653, 0x267F, 0x267F, 0x2693, 0x2693, 0x26A1, 0x26A1, 0x26AA, 0x26AB, 0x26BD, 0x26BE, 0x26C4, 0x26C5, 0x26CE, 0x26CE, 0x26D4, 0x26D4, 0x26EA, 0x26EA, 0x26F2, 0x26F3, 0x26F5, 0x26F5, 0x26FA, 0x26FA, 0x26FD, 0x26FD, 0x2705, 0x2705, 0x270A, 0x270B, 0x2728, 0x2728, 0x274C, 0x274C, 0x274E, 0x274E, 0x2753, 0x2755, 0x2757, 0x2757, 0x2795, 0x2797, 0x27B0, 0x27B0, 0x27BF, 0x27BF, 0x2B1B, 0x2B1C, 0x2B50, 0x2B50, 0x2B55, 0x2B55};
        UINT32 j, k, c = at(i, &j), mark = at(j, &k);
        if (ink(c)) return false;
        if (c >= 0x1F000 || mark == 0xFE0F || mark == 0xFE0E) return mark != 0xFE0E;
        for (const WCHAR *b = both; b < std::end(both); b += 2) if (c >= b[0] && c <= b[1]) return true;
        return false;
    }
    // Where the picture at i ends, with skin colours, flags and joined ones, and those that follow it.
    UINT32 pictures(UINT32 i) const {
        UINT32 j; at(i, &i);
        for (UINT32 c; (c = at(i, &j)); i = j)
            if (c == 0x200D) at(j, &j); else if (c != 0xFE0F && c != 0x20E3 && (c < 0xE0020 || c > 0xE007F) && !picture(i)) break;
        return std::min(i, n);
    }
};
struct Signs { UINT32 family; std::vector<DWRITE_UNICODE_RANGE> ranges;
    bool has(UINT32 c) const { auto r = std::upper_bound(ranges.begin(), ranges.end(), c, [](UINT32 c, auto &r) { return c < r.first; }); return r != ranges.begin() && c <= r[-1].last; } };
static IDWriteFont *of(UINT32 family, DWRITE_FONT_WEIGHT weight, DWRITE_FONT_STRETCH stretch, DWRITE_FONT_STYLE style, IDWriteFontCollection *from = installed) {
    IDWriteFontFamily *f; IDWriteFont *font = 0; if (FAILED(from->GetFontFamily(family, &f))) return 0;
    f->GetFirstMatchingFont(weight, stretch, style, &font); f->Release(); return font;
}
// What a font has, read when it is asked for the first time: first the plain ones of the system, then all, and last the package's own for Korean, Chinese and Japanese, which draws Japanese the Chinese way.
static const char16_t *plain[] = {u"Hiragino Sans", u"PingFang SC", u"Hiragino Sans GB", u"Apple SD Gothic Neo", u"Geeza Pro", u"Arial Hebrew", u"Thonburi", u"Arial Unicode MS", u"DejaVu Sans"};
static UINT32 named(const WCHAR *name) { UINT32 i; BOOL there = FALSE; installed->FindFamilyName(name, &i, &there); return there ? i : ~0u; }
static const Signs *signs(UINT32 i) {
    static std::map<UINT32, Signs> known; UINT32 family = i - std::size(plain); BOOL there = TRUE;
    if (i < std::size(plain) && (FAILED(installed->FindFamilyName((const WCHAR *)plain[i], &family, &there)) || !there)) return 0;
    auto [at, fresh] = known.try_emplace(family); at->second.family = family; if (!fresh) return &at->second;
    if (IDWriteFont *f = of(family, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL)) {
        // Not the systems' own emoji: they are pictures, which only Studio's font gives as coloured shapes.
        IDWriteFontFace *face; const void *data; UINT32 size; P context; BOOL pictures = FALSE;
        if (SUCCEEDED(f->CreateFontFace(&face))) { for (UINT32 tag : {DWRITE_MAKE_OPENTYPE_TAG('s', 'b', 'i', 'x'), DWRITE_MAKE_OPENTYPE_TAG('C', 'B', 'D', 'T')}) if (!pictures && SUCCEEDED(face->TryGetFontTable(tag, &data, &size, &context, &pictures)) && pictures) face->ReleaseFontTable(context); face->Release(); }
        IDWriteFont1 *f1; UINT32 n = 0; auto &r = at->second.ranges;
        if (!pictures && !f->IsSymbolFont() && SUCCEEDED(f->QueryInterface(__uuidof(IDWriteFont1), (P *)&f1))) { f1->GetUnicodeRanges(0, 0, &n); r.resize(n); if (n && FAILED(f1->GetUnicodeRanges(n, r.data(), &n))) r.clear(); f1->Release(); }
        f->Release();
    }
    return &at->second;
}
// In the first half of a line Wine takes the text of one language for shorter than it is, and the font ends there: in the middle of a word, where Arabic and Hindi letters then do not join. 0 stands for all of the text; our lines have one language.
struct Whole : IDWriteTextAnalysisSource {
    IDWriteTextAnalysisSource *s; Whole(IDWriteTextAnalysisSource *s) : s(s) {}
    HRESULT WINAPI QueryInterface(REFIID id, P *out) override { return s->QueryInterface(id, out); } ULONG WINAPI AddRef() override { return 1; } ULONG WINAPI Release() override { return 1; }
    HRESULT WINAPI GetTextAtPosition(UINT32 at, const WCHAR **t, UINT32 *n) override { return s->GetTextAtPosition(at, t, n); } HRESULT WINAPI GetTextBeforePosition(UINT32 at, const WCHAR **t, UINT32 *n) override { return s->GetTextBeforePosition(at, t, n); }
    DWRITE_READING_DIRECTION WINAPI GetParagraphReadingDirection() override { return s->GetParagraphReadingDirection(); } HRESULT WINAPI GetNumberSubstitution(UINT32 at, UINT32 *n, IDWriteNumberSubstitution **numbers) override { return s->GetNumberSubstitution(at, n, numbers); }
    HRESULT WINAPI GetLocaleName(UINT32 at, UINT32 *n, const WCHAR **name) override { HRESULT hr = s->GetLocaleName(at, n, name); *n = 0; return hr; }
};
static HRESULT choose(IDWriteFontFallback *self, IDWriteTextAnalysisSource *source, UINT32 from, UINT32 length, IDWriteFontCollection *base, const WCHAR *family, DWRITE_FONT_WEIGHT weight, DWRITE_FONT_STYLE style, DWRITE_FONT_STRETCH stretch, UINT32 *mapped, IDWriteFont **font, FLOAT *scale) {
    static UINT32 emoji = named(L"Twemoji Mozilla"), many = std::size(plain), own[] = {many + named(L"Renium Hangul"), many + named(L"Droid Sans Fallback")};
    Text s{}; if (!source || !length || FAILED(source->GetTextAtPosition(from, &s.t, &s.n)) || !s.t) return wineMap(self, source, from, length, base, family, weight, style, stretch, mapped, font, scale);
    s.n = std::min(s.n, length); UINT32 next, i; BOOL has = FALSE;
    if (emoji != ~0u && s.picture(0) && (*font = of(emoji, weight, stretch, style))) {
        if (SUCCEEDED((*font)->HasCharacter(s.at(0, &next), &has)) && has) { *mapped = s.pictures(0); *scale = 1; return S_OK; }
        (*font)->Release();
    }
    Whole whole(source); HRESULT hr = wineMap(self, &whole, from, length, base, family, weight, style, stretch, mapped, font, scale); if (FAILED(hr)) return hr;
    if (*font) { s.at(0, &i); while (i < *mapped && !(emoji != ~0u && s.picture(i))) s.at(i, &i); *mapped = std::min(i, *mapped); return hr; }
    // The font with the most of these signs in a row, so that Chinese is not drawn half in a Japanese one. Letters between them stay with the field's own font.
    UINT32 c = s.at(0, &next), best = 0; const Signs *with = 0; *mapped = std::min(next, s.n);
    if (c < 0xE000 || c >= 0xF900) for (UINT32 k = 0, all = many + installed->GetFontFamilyCount(); k < all + std::size(own) && (k < many || !with); k++) {
        if (k == own[0] || k == own[1]) continue;
        auto f = signs(k < all ? k : own[k - all]); UINT32 end = 0; if (!f) continue;
        for (i = 0; i < s.n; end = i) { c = s.at(i, &next); if ((i && c < 0x250) || !f->has(c)) break; i = next; }
        if (end > best) best = end, with = f;
    }
    if (with && (*font = of(with->family, weight, stretch, style))) *mapped = std::min(best, s.n), *scale = 1;
    // No font has it: the box of the field's own font for this one sign. Without a font Wine drew all that follows in the line as boxes.
    BOOL there; if (!base) base = installed;
    if (!*font && family && SUCCEEDED(base->FindFamilyName(family, &i, &there)) && there) *font = of(i, weight, stretch, style, base);
    return hr;
}
// What only asks for colour or for none belongs to the sign before it.
static HRESULT WINAPI mapping(IDWriteFontFallback *self, IDWriteTextAnalysisSource *source, UINT32 from, UINT32 length, IDWriteFontCollection *base, const WCHAR *family, DWRITE_FONT_WEIGHT weight, DWRITE_FONT_STYLE style, DWRITE_FONT_STRETCH stretch, UINT32 *mapped, IDWriteFont **font, FLOAT *scale) {
    HRESULT hr = choose(self, source, from, length, base, family, weight, style, stretch, mapped, font, scale); const WCHAR *t; UINT32 n;
    if (SUCCEEDED(hr) && *font && *mapped < length && SUCCEEDED(source->GetTextAtPosition(from + *mapped, &t, &n)) && t && n && *t >> 4 == 0xFE0) ++*mapped;
    return hr;
}

// Wine splits text at the sign that joins emoji, gives the one that asks for colour a width of its own, and leaves the letters of India and Southeast Asia in the order they are typed. HarfBuzz shapes those, all others stay with Wine.
static bool ours(const WCHAR *t, UINT32 n) {
    return std::any_of(t, t + n, [](WCHAR c) { return (c >= 0x900 && c < 0x10A0) || (c >= 0x1700 && c < 0x1D00) || (c >= 0xA800 && c < 0xAC00) || c >> 11 == 0x1B || c >> 4 == 0xFE0 || c >> 8 == 0x27 || c == 0x3030; });
}
static hb_font_t *font(IDWriteFontFace *face) {
    static std::map<IDWriteFontFace *, hb_font_t *> all; auto &font = all[face]; if (font) return font;
    face->AddRef();  // known by its address
    hb_face_t *f = hb_face_create_for_tables([](hb_face_t *, hb_tag_t tag, void *face) -> hb_blob_t * {
        struct Table { IDWriteFontFace *face; P context; }; const void *data; UINT32 size; P context; BOOL there = FALSE;
        if (FAILED(((IDWriteFontFace *)face)->TryGetFontTable(__builtin_bswap32(tag), &data, &size, &context, &there)) || !there) return 0;
        return hb_blob_create((const char *)data, size, HB_MEMORY_MODE_READONLY, new Table{(IDWriteFontFace *)face, context}, [](P p) { auto t = (Table *)p; t->face->ReleaseFontTable(t->context); delete t; });
    }, face, 0);
    hb_face_set_index(f, face->GetIndex()); font = hb_font_create(f); hb_face_destroy(f); return font;
}
// Its glyphs in the order of the text, sizes in the font's own units.
static hb_buffer_t *shaped(const WCHAR *t, UINT32 n, IDWriteFontFace *face, BOOL left) {
    static hb_buffer_t *b = hb_buffer_create(); hb_buffer_clear_contents(b); hb_buffer_add_utf16(b, (const uint16_t *)t, n, 0, n);
    hb_buffer_set_direction(b, left ? HB_DIRECTION_RTL : HB_DIRECTION_LTR); hb_buffer_guess_segment_properties(b); hb_shape(font(face), b, 0, 0); if (left) hb_buffer_reverse(b); return b;
}
// Where only the emoji font has an `ink` sign: the one shape it is made of there, which is a glyph without a colour.
static UINT16 shape(IDWriteFontFace *face, UINT16 glyph) {
    hb_blob_t *table = hb_face_reference_table(hb_font_get_face(font(face)), HB_TAG('C', 'O', 'L', 'R')); UINT32 size; auto d = (const BYTE *)hb_blob_get_data(table, &size);
    auto word = [&](UINT32 at) { return UINT32(d[at] << 8 | d[at + 1]); }; UINT32 n = size ? word(2) : 0;
    for (UINT32 at = n ? word(4) << 16 | word(6) : 0; n--; at += 6) if (word(at) == glyph) { if (word(at + 4) == 1) glyph = word((word(8) << 16 | word(10)) + 4 * word(at + 2)); break; }
    hb_blob_destroy(table); return glyph;
}
typedef HRESULT (WINAPI *Glyphs)(IDWriteTextAnalyzer *, const WCHAR *, UINT32, IDWriteFontFace *, BOOL, BOOL, const DWRITE_SCRIPT_ANALYSIS *, const WCHAR *, IDWriteNumberSubstitution *, const DWRITE_TYPOGRAPHIC_FEATURES **, const UINT32 *, UINT32, UINT32, UINT16 *, DWRITE_SHAPING_TEXT_PROPERTIES *, UINT16 *, DWRITE_SHAPING_GLYPH_PROPERTIES *, UINT32 *);
static Glyphs wineGlyphs;
static HRESULT WINAPI glyphs(IDWriteTextAnalyzer *self, const WCHAR *t, UINT32 n, IDWriteFontFace *face, BOOL side, BOOL left, const DWRITE_SCRIPT_ANALYSIS *script, const WCHAR *locale, IDWriteNumberSubstitution *numbers, const DWRITE_TYPOGRAPHIC_FEATURES **features, const UINT32 *lengths, UINT32 ranges, UINT32 room, UINT16 *clusters, DWRITE_SHAPING_TEXT_PROPERTIES *letters, UINT16 *glyph, DWRITE_SHAPING_GLYPH_PROPERTIES *props, UINT32 *count) {
    if (!ours(t, n)) return wineGlyphs(self, t, n, face, side, left, script, locale, numbers, features, lengths, ranges, room, clusters, letters, glyph, props, count);
    auto g = hb_buffer_get_glyph_infos(shaped(t, n, face, left), count); if (*count > room) return E_NOT_SUFFICIENT_BUFFER;
    // Nothing but signs that are never seen, in a font without a space: Wine does not take a piece without a glyph.
    if (!*count) return wineGlyphs(self, t, n, face, side, left, script, locale, numbers, features, lengths, ranges, room, clusters, letters, glyph, props, count);
    memset(letters, 0, n * sizeof *letters); memset(props, 0, *count * sizeof *props);
    for (UINT32 i = 0, k = 0; i < *count; i++) {
        glyph[i] = g[i].codepoint; props[i].isClusterStart = !i || g[i].cluster != g[i - 1].cluster; if (!props[i].isClusterStart) continue;
        UINT32 end = i; while (end < *count && g[end].cluster == g[i].cluster) end++;
        for (UINT32 stop = end < *count ? g[end].cluster : n; k < stop; k++) clusters[k] = i;
        UINT32 next; if (ink(Text{t, n}.at(g[i].cluster, &next))) glyph[i] = shape(face, glyph[i]);
    }
    return S_OK;
}
typedef HRESULT (WINAPI *Places)(IDWriteTextAnalyzer *, const WCHAR *, const UINT16 *, DWRITE_SHAPING_TEXT_PROPERTIES *, UINT32, const UINT16 *, const DWRITE_SHAPING_GLYPH_PROPERTIES *, UINT32, IDWriteFontFace *, FLOAT, BOOL, BOOL, const DWRITE_SCRIPT_ANALYSIS *, const WCHAR *, const DWRITE_TYPOGRAPHIC_FEATURES **, const UINT32 *, UINT32, FLOAT *, DWRITE_GLYPH_OFFSET *);
static Places winePlaces;
static HRESULT WINAPI places(IDWriteTextAnalyzer *self, const WCHAR *t, const UINT16 *clusters, DWRITE_SHAPING_TEXT_PROPERTIES *letters, UINT32 n, const UINT16 *glyph, const DWRITE_SHAPING_GLYPH_PROPERTIES *props, UINT32 count, IDWriteFontFace *face, FLOAT size, BOOL side, BOOL left, const DWRITE_SCRIPT_ANALYSIS *script, const WCHAR *locale, const DWRITE_TYPOGRAPHIC_FEATURES **features, const UINT32 *lengths, UINT32 ranges, FLOAT *advances, DWRITE_GLYPH_OFFSET *offsets) {
    if (!ours(t, n)) return winePlaces(self, t, clusters, letters, n, glyph, props, count, face, size, side, left, script, locale, features, lengths, ranges, advances, offsets);
    UINT32 all; auto p = hb_buffer_get_glyph_positions(shaped(t, n, face, left), &all); if (!all) return winePlaces(self, t, clusters, letters, n, glyph, props, count, face, size, side, left, script, locale, features, lengths, ranges, advances, offsets);
    float unit = size / hb_face_get_upem(hb_font_get_face(font(face)));
    for (UINT32 i = 0; i < std::min(count, all); i++) advances[i] = p[i].x_advance * unit, offsets[i] = {p[i].x_offset * (left ? -unit : unit), p[i].y_offset * unit};
    return S_OK;
}
// The joining signs belong to the letters around them; Wine reports each as a piece of its own, and counts the last picture of a joined one with the letters after it.
struct Pieces : IDWriteTextAnalysisSink {
    struct Piece { UINT32 at, n; DWRITE_SCRIPT_ANALYSIS script; }; std::vector<Piece> all;
    HRESULT WINAPI QueryInterface(REFIID, P *out) override { *out = this; return S_OK; } ULONG WINAPI AddRef() override { return 1; } ULONG WINAPI Release() override { return 1; }
    HRESULT WINAPI SetScriptAnalysis(UINT32 at, UINT32 n, const DWRITE_SCRIPT_ANALYSIS *script) override { all.push_back({at, n, *script}); return S_OK; }
    HRESULT WINAPI SetLineBreakpoints(UINT32, UINT32, const DWRITE_LINE_BREAKPOINT *) override { return S_OK; } HRESULT WINAPI SetBidiLevel(UINT32, UINT32, UINT8, UINT8) override { return S_OK; } HRESULT WINAPI SetNumberSubstitution(UINT32, UINT32, IDWriteNumberSubstitution *) override { return S_OK; }
};
typedef HRESULT (WINAPI *Scripts)(IDWriteTextAnalyzer *, IDWriteTextAnalysisSource *, UINT32, UINT32, IDWriteTextAnalysisSink *);
static Scripts wineScripts;
static HRESULT WINAPI scripts(IDWriteTextAnalyzer *self, IDWriteTextAnalysisSource *source, UINT32 from, UINT32 n, IDWriteTextAnalysisSink *sink) {
    const WCHAR *t; UINT32 have; if (!source || FAILED(source->GetTextAtPosition(from, &t, &have)) || !t || !ours(t, std::min(n, have))) return wineScripts(self, source, from, n, sink);
    Pieces p; HRESULT hr = wineScripts(self, source, from, n, &p); if (FAILED(hr)) return hr; bool joins = false; std::vector<Pieces::Piece> out;
    for (auto &a : p.all) {
        if (Text s{t + (a.at - from), a.n}; joins && s.picture(0)) { UINT32 k = s.pictures(0); out.back().n += k, a.at += k, a.n -= k; if (!a.n) continue; }
        const WCHAR *s = t + (a.at - from); bool after = !out.empty() && a.at > from && ours(s - 1, 1);
        bool sign = a.script.shapes == DWRITE_SCRIPT_SHAPES_NO_VISUAL && (*s == 0x200C || *s == 0x200D || (*s == 0xDB40 && a.n > 1));
        if ((sign && after) || (joins && a.script.script == out.back().script.script && a.script.shapes == out.back().script.shapes)) out.back().n += a.n; else out.push_back(a);
        joins = sign && after;
    }
    for (auto &a : out) if (FAILED(hr = sink->SetScriptAnalysis(a.at, a.n, &a.script))) return hr;
    return hr;
}
void letters(IDWriteFactory3 *f) {
    IDWriteFontFallback *list; IDWriteTextAnalyzer *a;
    if (SUCCEEDED(((IDWriteFactory *)f)->GetSystemFontCollection(&installed, FALSE)) && SUCCEEDED(f->GetSystemFontFallback(&list))) { wineMap = (Map)(*(P **)list)[3]; patch(list, 3, (P)mapping); list->Release(); }
    if (SUCCEEDED(f->CreateTextAnalyzer(&a))) { P *t = *(P **)a; wineScripts = (Scripts)t[3], wineGlyphs = (Glyphs)t[7], winePlaces = (Places)t[8]; patch(a, 3, (P)scripts), patch(a, 7, (P)glyphs), patch(a, 8, (P)places); a->Release(); }
}
