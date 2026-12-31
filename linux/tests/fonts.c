/* fonts.exe [FOLDER [NAME]]: what one more size of each font costs in private memory (patch 0050), and sums over letters,
 * measures and tables, to compare two builds. Then eight threads draw at once; each sum has to stay as it was.
 * FOLDER has more fonts, NAME picks those with it in their name.
 *   x86_64-w64-mingw32-gcc -O2 -o fonts.exe fonts.c -lgdi32 -lpsapi */
#include <windows.h>
#include <psapi.h>
#include <stdio.h>
static SIZE_T used(void)
{
    PROCESS_MEMORY_COUNTERS_EX d = {sizeof d};
    GetProcessMemoryInfo(GetCurrentProcess(), (void *)&d, sizeof d);
    return d.PrivateUsage >> 10;
}

static const char *only;
static char names[600][LF_FACESIZE];
static int count;
static int CALLBACK one(const LOGFONTA *lf, const TEXTMETRICA *tm, DWORD type, LPARAM l)
{
    for (int i = 0; i < count; i++)
        if (!strcmp(names[i], lf->lfFaceName)) return 1;
    if (only && !strstr(lf->lfFaceName, only)) return 1;
    if (count < 600 && lf->lfFaceName[0] != '@') strcpy(names[count++], lf->lfFaceName);
    return 1;
}

static unsigned sum(unsigned h, const void *p, size_t n)
{
    const unsigned char *b = p;
    while (n--) h = (h ^ *b++) * 16777619u;
    return h;
}

static unsigned draw(HDC dc, HFONT f, int size)
{
    static const WCHAR text[] = {'A', 'g', '1', '%', 0xe9, 0x42f, 0x5e73, 0};
    static __thread BYTE buf[400000];
    MAT2 m = {{0, 1}, {0, 0}, {0, 0}, {0, 1}};
    unsigned h = 2166136261u;
    HGDIOBJ old = SelectObject(dc, f);
    TEXTMETRICW tm;
    OUTLINETEXTMETRICW otm = {sizeof otm};
    ABC abc[96];
    SIZE s;
    KERNINGPAIR k[64];
    memset(&tm, 0, sizeof tm);
    GetTextMetricsW(dc, &tm);
    h = sum(h, &tm, FIELD_OFFSET(TEXTMETRICW, tmItalic));
    if (GetOutlineTextMetricsW(dc, sizeof otm, &otm)) h = sum(h, &otm.otmAscent, 40);
    memset(abc, 0, sizeof abc);
    GetCharABCWidthsW(dc, 32, 127, abc);
    h = sum(h, abc, sizeof abc);
    for (int i = 0; text[i]; i++) {
        static const UINT fmt[] = {GGO_GRAY8_BITMAP, GGO_BITMAP, GGO_NATIVE};
        for (int j = 0; j < 3; j++) {
            GLYPHMETRICS g;
            memset(&g, 0, sizeof g);
            DWORD n = GetGlyphOutlineW(dc, text[i], fmt[j], &g, sizeof buf, buf, &m);
            h = sum(h, &g, sizeof g);
            if (n && n != GDI_ERROR && n <= sizeof buf) h = sum(h, buf, n);
        }
        GetTextExtentPoint32W(dc, text + i, 1, &s);
        h = sum(h, &s, sizeof s);
    }
    DWORD n = GetKerningPairsW(dc, 64, k);
    if (n && n <= 64) h = sum(h, k, n * sizeof *k);
    SelectObject(dc, old);
    return h;
}

static HFONT keep[600][12];
static unsigned want[600][12];
static volatile LONG wrong, drawn;
static DWORD until;
static unsigned tables(HDC dc, HFONT f)
{
    static __thread BYTE b[70000];
    unsigned h = 2166136261u;
    HGDIOBJ old = SelectObject(dc, f);
    static const DWORD tag[] = {0, 0x64616568, 0x322f534f, 0x70616d63, 0x20464643, 0x46435454};
    static const WCHAR t[] = {'A', 'z', 0x3b1, 0x5e73, 0x7530, 0xac00, 0};
    WORD g[6];
    for (int i = 0; i < 6; i++) {
        DWORD n = GetFontData(dc, tag[i], 0, b, sizeof b);
        h = sum(h, &n, 4);
        if (n != GDI_ERROR) h = sum(h, b, n < sizeof b ? n : sizeof b);
    }
    memset(g, 0, sizeof g);
    GetGlyphIndicesW(dc, t, 6, g, GGI_MARK_NONEXISTING_GLYPHS);
    h = sum(h, g, sizeof g);
    DWORD n = GetFontUnicodeRanges(dc, 0);
    h = sum(h, &n, 4);
    if (n && n < sizeof b) {
        memset(b, 0, n);
        GetFontUnicodeRanges(dc, (GLYPHSET *)b);
        h = sum(h, b, n);
    }
    SelectObject(dc, old);
    return h;
}

static unsigned both(HDC dc, int i, int s)
{
    return draw(dc, keep[i][s], s) ^ tables(dc, keep[i][s]) * 31;
}

static DWORD WINAPI worker(void *a)
{
    unsigned r = 12345 + 777 * (unsigned)(UINT_PTR)a;
    HDC dc = CreateCompatibleDC(0);
    while (GetTickCount() < until) {
        r = r * 1103515245 + 12345;
        int i = (r >> 8) % count;
        for (int k = 0; k < 6; k++) {
            r = r * 1103515245 + 12345;
            int s = (r >> 10) % 12;
            if (r & 64) {
                HFONT f = CreateFontA(-(9 + s * 3) - 1, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, 0, 0, CLEARTYPE_QUALITY,
                                      0, names[i]);
                draw(dc, f, s);
                DeleteObject(f);
            }
            if (both(dc, i, s) != want[i][s]) InterlockedIncrement(&wrong);
            InterlockedIncrement(&drawn);
        }
    }
    DeleteDC(dc);
    return 0;
}

int main(int c, char **v)
{
    only = c > 2 && v[2][0] != '-' ? v[2] : 0;
    setbuf(stdout, 0);
    HDC dc = CreateCompatibleDC(0);
    LOGFONTA lf = {0};
    lf.lfCharSet = DEFAULT_CHARSET;
    WIN32_FIND_DATAA fd;
    char path[600];
    int added = 0;
    if (c > 1) {
        snprintf(path, sizeof path, "%s\\*.?t?", v[1]);
        HANDLE f = FindFirstFileA(path, &fd);
        if (f != INVALID_HANDLE_VALUE) {
            do {
                snprintf(path, sizeof path, "%s\\%s", v[1], fd.cFileName);
                added += AddFontResourceExA(path, FR_PRIVATE, 0);
            } while (FindNextFileA(f, &fd));
            FindClose(f);
        }
    }
    EnumFontFamiliesExA(dc, &lf, one, 0, 0);
    printf("%d fonts added, %d families, %zu KiB\n", added, count, used());
    SIZE_T all = used();
    unsigned total = 2166136261u;
    DWORD at = GetTickCount();
    for (int i = 0; i < count; i++) {
        SIZE_T k0 = used(), k1 = 0;
        unsigned h = 0;
        for (int s = 0; s < 12; s++) {
            keep[i][s] =
                CreateFontA(-(9 + s * 3), 0, s == 7 ? 300 : 0, 0, s == 5 ? 700 : 400, s == 6, 0, 0, DEFAULT_CHARSET, 0,
                            0, s == 4 ? ANTIALIASED_QUALITY : CLEARTYPE_QUALITY, 0, names[i]);
            h = sum(h, &(unsigned){draw(dc, keep[i][s], s)}, 4);
            if (s == 0) k1 = used();
        }
        for (int s = 11; s >= 0; s -= 2)
            h = sum(h, &(unsigned){draw(dc, keep[i][s], s)}, 4); /* back and forth between sizes */
        SIZE_T k2 = used();
        total = sum(total, &h, 4);
        if (c > 2 || k2 - k1 > 1500)
            printf("%-34s first %5zu, each more %5zu KiB, %08x\n", names[i], k1 - k0, (k2 - k1) / 11, h);
    }
    printf("all sizes open: %zu KiB more, %lu ms, sum %08x\n", used() - all, GetTickCount() - at, total);
    for (int i = 0; i < count; i++)
        for (int s = 0; s < 12; s++) {
            want[i][s] = both(dc, i, s);
            total = sum(total, &want[i][s], 4);
        }
    printf("with tables: sum %08x, %zu KiB more\n", total, used() - all);
    HANDLE t[8];
    until = GetTickCount() + 8000;
    for (int i = 0; i < 8; i++) t[i] = CreateThread(0, 0, worker, (void *)(UINT_PTR)i, 0, 0);
    WaitForMultipleObjects(8, t, TRUE, INFINITE);
    printf("8 threads: %ld drawn, %ld wrong, %zu KiB more\n", drawn, wrong, used() - all);
    for (int i = 0; i < count; i++)
        for (int s = 0; s < 12; s++) DeleteObject(keep[i][s]);
    printf("closed: %zu KiB more\n", used() - all);
    return 0;
}
