// A frame as a PNG, for a film of 60 a second. Apple's writer took 43 ms of a processor for one of
// 1920x1080, and zlib does at its fastest. Almost all of that is the search for bytes that come again,
// which a frame hardly has. This only looks for runs of zeros, which the filters leave of even areas,
// and gives the bytes one Huffman code for the whole picture.
// Nothing here is Studio's, see tests/png.cpp.
#pragma once
#include <arm_neon.h>
#include <zlib.h>
#include <algorithm>
#include <cstdint>
#include <cstring>
#include <vector>

namespace png {
enum { END = 256, TEN = 264, MOST = 285, CODES }; // for runs of 10 and of 258 bytes, by deflate's numbers
constexpr int LONGEST = 12; // of a code, in bits: four fit into the buffer beside what waits in it

struct Rows {
    size_t width, row = width * 3;
    // Loads and stores go up to 15 bytes past the end.
    std::vector<uint8_t> last = std::vector<uint8_t>(row + 16), now = last, left = last, up = last;

    // The row in RGB as its difference to the pixel on the left or to the one above, whichever is
    // smaller, behind the number of that filter.
    void next(const uint8_t *bgra, uint8_t *out) {
        std::swap(last, now);
        size_t x = 0;
        for (; x + 16 <= width; x += 16) {
            auto p = vld4q_u8(bgra + x * 4);
            vst3q_u8(now.data() + x * 3, (uint8x16x3_t{{p.val[2], p.val[1], p.val[0]}}));
        }
        for (; x < width; x++)
            for (int c = 0; c < 3; c++) now[x * 3 + c] = bgra[x * 4 + 2 - c];
        uint64_t lefts = 0, ups = 0;
        auto size = [](uint8x16_t v) { return vaddlvq_u8(vreinterpretq_u8_s8(vabsq_s8(vreinterpretq_s8_u8(v)))); };
        for (size_t i = 0; i < row; i += 16) {
            auto here = vld1q_u8(now.data() + i);
            auto beside = i ? vld1q_u8(now.data() + i - 3) : vextq_u8(vdupq_n_u8(0), here, 13);
            auto l = vsubq_u8(here, beside), u = vsubq_u8(here, vld1q_u8(last.data() + i));
            vst1q_u8(left.data() + i, l);
            vst1q_u8(up.data() + i, u);
            lefts += size(l);
            ups += size(u);
        }
        bool sub = lefts <= ups;
        *out = sub ? 1 : 2;
        memcpy(out + 1, sub ? left.data() : up.data(), row);
    }
};

// Goes through a row as deflate gets it: eight bytes at most, or a run of the zero before.
template<typename Bytes, typename Run> void parts(const uint8_t *p, const uint8_t *end, Bytes bytes, Run run) {
    uint64_t eight;
    while (p + 8 <= end) {
        memcpy(&eight, p, 8);
        if (eight) {
            bytes(p, 8);
            p += 8;
            continue;
        }
        auto from = p;
        for (p += 8; p + 8 <= end; p += 8) {
            memcpy(&eight, p, 8);
            if (eight) break;
        }
        bytes(from++, 1);
        for (; p - from >= 258; from += 258) run(MOST);
        for (; p - from >= 10; from += 10) run(TEN);
        bytes(from, p - from);
    }
    if (p < end) bytes(p, end - p);
}

struct Codes {
    struct { uint16_t code, bits; } of[CODES]{};

    // By how often each comes. Where one gets too long, the rare ones count for more.
    explicit Codes(std::vector<uint32_t> often) {
        std::vector<int> order;
        for (int i = 0; i < CODES; i++)
            if (often[i]) order.push_back(i);
        for (int longest = LONGEST + 1; longest > LONGEST;) {
            std::stable_sort(order.begin(), order.end(), [&](int a, int b) { return often[a] < often[b]; });
            // Huffman with two queues: the bytes, and the pairs in the order in which they were made.
            size_t n = order.size(), all = 2 * n - 1, one = 0, two = n;
            std::vector<uint64_t> weight(all);
            std::vector<size_t> parent(all), depth(all);
            for (size_t i = 0; i < n; i++) weight[i] = often[order[i]];
            for (size_t made = n; made < all; made++)
                for (int half = 0; half < 2; half++) {
                    auto &from = one < n && (two == made || weight[one] <= weight[two]) ? one : two;
                    weight[made] += weight[from];
                    parent[from++] = made;
                }
            for (size_t i = all - 1; i--;) depth[i] = depth[parent[i]] + 1;
            longest = (int)depth[0];
            for (size_t i = 0; i < n; i++) {
                of[order[i]].bits = (uint16_t)depth[i];
                often[order[i]] = often[order[i]] / 2 + 1;
            }
        }
        unsigned next = 0;
        for (int length = 1; length <= LONGEST; length++, next <<= 1)
            for (auto &c : of)
                if (c.bits == length) c.code = __builtin_bitreverse16((uint16_t)next++) >> (16 - length);
    }
};

struct Bits {
    uint8_t *to;
    uint64_t waiting = 0;
    int have = 0;
    void put(uint64_t value, int n) { waiting |= value << have; have += n; }
    void write() {
        memcpy(to, &waiting, 8);
        to += have >> 3;
        waiting >>= have & ~7;
        have &= 7;
    }
};

inline uint8_t *big(uint8_t *to, size_t value) {
    auto turned = __builtin_bswap32((uint32_t)value);
    memcpy(to, &turned, 4);
    return to + 4;
}
// What is in a chunk begins eight bytes behind it, after its length and name.
inline uint8_t *finish(uint8_t *chunk, const char *name, uint8_t *end) {
    memcpy(chunk + 4, name, 4);
    big(chunk, end - chunk - 8);
    return big(end, crc32(0, chunk + 4, (uInt)(end - chunk - 4)));
}

// As many bytes as a picture of this size takes at most.
inline size_t room(size_t width, size_t height) { return (width * 3 + 1) * height * LONGEST / 8 + 1024; }

// Writes the picture and returns its end.
inline uint8_t *write(const uint8_t *bgra, size_t width, size_t height, uint8_t *to) {
    std::vector<uint8_t> line(width * 3 + 1);
    auto end = line.data() + line.size();
    // Every sixteenth row says how often each byte comes. All get a code, for the other rows.
    std::vector<uint32_t> often(CODES);
    std::fill_n(often.begin(), END + 1, 1);
    often[TEN] = often[MOST] = 1;
    Rows some{width};
    for (size_t y = 0; y < height; y += y % 16 ? 15 : 1) {
        some.next(bgra + y * width * 4, line.data());
        if (y % 16 == 0 && y + 1 < height) continue; // only the one above it
        parts(line.data(), end, [&](const uint8_t *p, size_t n) { while (n--) often[*p++]++; }, [&](int run) { often[run]++; });
    }
    const Codes codes(std::move(often));

    memcpy(to, "\x89PNG\r\n\x1a\n", 8);
    auto head = to + 8;
    big(big(head + 8, width), height);
    memcpy(head + 16, "\x08\x02\0\0", 5); // eight bits, RGB
    auto data = finish(head, "IHDR", head + 21);
    data[8] = 0x78, data[9] = 0x01;
    Bits bits{data + 10};
    // One block with codes of its own, whose lengths are told in four bits each.
    bits.put(1 | 2 << 1 | (CODES - 257) << 3 | 15 << 13, 17);
    for (int i = 0; i < 19; i++) {
        bits.put(i < 3 ? 0 : 4, 3);
        bits.write();
    }
    auto length = [&](int n) { bits.put(__builtin_bitreverse8((uint8_t)n) >> 4, 4); bits.write(); };
    for (auto &c : codes.of) length(c.bits);
    length(1); // of the only distance, 1

    // Inlined even where the compiler goes for size, and joined in pairs, which the processor does side by side.
    auto bytes = [&](const uint8_t *p, size_t n) __attribute__((always_inline)) {
        for (; n >= 4; n -= 4, p += 4) {
            auto a = codes.of[p[0]], b = codes.of[p[1]], c = codes.of[p[2]], d = codes.of[p[3]];
            uint64_t first = a.code | b.code << a.bits, second = c.code | d.code << c.bits;
            bits.put(first | second << (a.bits + b.bits), a.bits + b.bits + c.bits + d.bits);
            bits.write();
        }
        for (; n; n--, p++) {
            bits.put(codes.of[*p].code, codes.of[*p].bits);
            bits.write();
        }
    };
    auto run = [&](int which) __attribute__((always_inline)) {
        auto c = codes.of[which];
        bits.put(c.code, c.bits + 1); // with the distance, a zero
        bits.write();
    };
    Rows rows{width};
    auto sum = adler32(0, nullptr, 0);
    for (size_t y = 0; y < height; y++) {
        rows.next(bgra + y * width * 4, line.data());
        sum = adler32(sum, line.data(), (uInt)line.size());
        parts(line.data(), end, bytes, run);
    }
    bits.put(codes.of[END].code, codes.of[END].bits + 7); // up to a whole byte
    bits.write();
    auto tail = finish(data, "IDAT", big(bits.to, sum));
    return finish(tail, "IEND", tail + 8);
}
}
