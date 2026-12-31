// Whether a frame comes out of png.h as it went in, whatever is on it. The unit tests of mac_way.rs
// build and run this.
#include "../headless/png.h"
#include <cstdio>
#include <cstdlib>

#define CHECK(what) do { if (!(what)) { printf("png.cpp:%d: %zux%zu of kind %d: %s\n", __LINE__, w, h, kind, #what); exit(1); } } while (0)

static uint32_t number(const uint8_t *p) { return (uint32_t)p[0] << 24 | p[1] << 16 | p[2] << 8 | p[3]; }

static void there_and_back(size_t w, size_t h, int kind) {
    std::vector<uint8_t> in(w * h * 4);
    uint32_t r = 1;
    for (size_t i = 0; i < in.size(); i++) {
        r = r * 1664525 + 1013904223;
        size_t x = i / 4 % w, y = i / 4 / w;
        in[i] = kind == 0 ? 0 : kind == 1 ? r >> 24 : kind == 2 ? x + y * 2 : kind == 3 ? (x / 90 ^ y / 7) * 40 + (r >> 30) :
            r % 5000 ? 255 : r >> 24;
    }
    std::vector<uint8_t> out(png::room(w, h));
    auto end = png::write(in.data(), w, h, out.data()), p = out.data();
    CHECK(end <= out.data() + out.size() && !memcmp(p, "\x89PNG\r\n\x1a\n", 8));
    p += 8;
    std::vector<uint8_t> rows((w * 3 + 1) * h);
    for (const char *name : {"IHDR", "IDAT", "IEND"}) {
        auto n = number(p);
        CHECK(p + n + 12 <= end && !memcmp(p + 4, name, 4) && number(p + 8 + n) == crc32(0, p + 4, n + 4));
        if (name[1] == 'H') CHECK(n == 13 && number(p + 8) == w && number(p + 12) == h);
        uLongf size = rows.size();
        if (name[1] == 'D') CHECK(uncompress(rows.data(), &size, p + 8, n) == Z_OK && size == rows.size());
        p += n + 12;
    }
    CHECK(p == end);
    for (size_t y = 0; y < h; y++) {
        auto row = rows.data() + y * (w * 3 + 1) + 1;
        CHECK(row[-1] == 1 || row[-1] == 2);
        for (size_t i = 0; i < w * 3; i++) {
            if (row[-1] == 1) row[i] += i < 3 ? 0 : row[i - 3];
            else row[i] += y ? row[(ptrdiff_t)i - (ptrdiff_t)(w * 3 + 1)] : 0;
            CHECK(row[i] == in[(y * w + i / 3) * 4 + 2 - i % 3]);
        }
    }
}

int main() {
    for (int kind = 0; kind < 5; kind++) {
        for (size_t w = 1; w < 40; w++) there_and_back(w, 1 + w * 7 % 35, kind);
        there_and_back(1366, 40, kind);
        there_and_back(1920, 33, kind);
    }
}
