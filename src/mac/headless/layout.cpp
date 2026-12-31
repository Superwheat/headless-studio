// Find the functions of Studio that our adapter uses, in the version at hand.
//
//   layout --write STUDIO ADDRESS...    the functions around these addresses, as they are there
//   layout STUDIO layout.txt            where their instructions are in this Studio
//
// Every build deals out addresses anew, and a weekly one also some registers and fields. So the table
// has two hashes for each instruction: all of it but the distances the linker fills in, and only what
// it does. A function is the one whose instructions follow each other the same way. Where several do,
// as with templates, its neighbours decide, since the functions of one source file stay together, or
// else those that call it.
// The answer has a line for each: `function`, its address in the table's Studio and here, how many
// instructions it had and has, how alike the two are, of 1000, and how many calls say that it is
// the one. A `candidate` has only two addresses: a similar body still needing
// confirmation from its method slot. Only a function has rows of instructions:
// address there and here, how many, and before that whether they are the `same`, or only do the same
// with an`other` register or number. layout.py decides what that is good for. All numbers are hex.
#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fcntl.h>
#include <functional>
#include <mach-o/loader.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unordered_map>
#include <vector>

enum { ROUND = 24 }; // neighbours on each side
struct Word { uint16_t all, kind; };
struct Known {
    uint32_t address, size;
    uint32_t round[2 * ROUND];
    std::vector<Word> words;
    std::vector<std::pair<uint32_t, uint32_t>> callers, callees; // which known function and at which instruction
    int64_t found, byCalls = -1, byBody = -1;
    float alike;
    int agreed;
    std::vector<struct Pair> pairs;
};
struct Pair { uint32_t was, is; bool same; };
struct Studio {
    const uint32_t *code;
    uint32_t offset, size; // of __text, in bytes and in instructions
    std::vector<uint32_t> starts, hashes;
    std::vector<Word> words;
    uint32_t address(size_t f) const { return offset + starts[f] * 4; }
    uint32_t length(size_t f) const { return starts[f + 1] - starts[f]; }
    size_t count() const { return starts.size() - 1; }
};

static uint16_t mix(uint32_t x) { return (x * 0x9e3779b1u ^ (x >> 15) * 0x85ebca77u) >> 16; }

static bool load(const char *path, Studio &s) {
    int fd = open(path, O_RDONLY);
    struct stat st;
    if (fd < 0 || fstat(fd, &st) || st.st_size < long(sizeof(mach_header_64))) return false;
    auto file = (const uint8_t *)mmap(nullptr, st.st_size, PROT_READ, MAP_PRIVATE, fd, 0);
    auto header = (const mach_header_64 *)file;
    if (file == MAP_FAILED || header->magic != MH_MAGIC_64 || header->cputype != CPU_TYPE_ARM64) return false;
    const uint8_t *starts = nullptr, *end = nullptr;
    s.size = 0;
    auto command = (const load_command *)(header + 1);
    for (uint32_t i = 0; i < header->ncmds; ++i, command = (const load_command *)((const uint8_t *)command + command->cmdsize)) {
        if (command->cmd == LC_SEGMENT_64) {
            auto segment = (const segment_command_64 *)command;
            auto section = (const section_64 *)(segment + 1);
            for (uint32_t k = 0; k < segment->nsects; ++k)
                if (!strncmp(section[k].sectname, "__text", 16)) s.offset = section[k].offset, s.size = section[k].size / 4;
        } else if (command->cmd == LC_FUNCTION_STARTS) {
            auto data = (const linkedit_data_command *)command;
            starts = file + data->dataoff;
            end = starts + data->datasize;
        }
    }
    if (!starts || !s.size || s.offset + s.size * 4ull > uint64_t(st.st_size)) return false;
    s.code = (const uint32_t *)(file + s.offset);
    for (uint64_t at = 0; starts < end;) {
        uint64_t step = 0;
        for (int shift = 0; starts < end; shift += 7) {
            step |= uint64_t(*starts & 127) << shift;
            if (!(*starts++ & 128)) break;
        }
        if (!step) break;
        at += step;
        if (at >= s.offset && (at - s.offset) / 4 < s.size) s.starts.push_back((at - s.offset) / 4);
    }
    if (s.starts.empty()) return false;
    s.starts.push_back(s.size);

    s.words.resize(s.size);
    s.hashes.resize(s.count());
    for (size_t f = 0; f < s.count(); ++f) {
        bool page[32] = {}; // registers that an ADRP of this function has loaded
        uint32_t hash = 0;
        for (auto i = s.starts[f]; i < s.starts[f + 1]; ++i) {
            uint32_t x = s.code[i], all = x, kind;
            unsigned rd = x & 31, rn = (x >> 5) & 31;
            bool memory = (x & 0x3b000000) == 0x39000000, add = (x & 0x1f800000) == 0x11000000;
            if ((x & 0x7c000000) == 0x14000000) all = kind = x & 0xfc000000;                 // B, BL
            else if ((x & 0x1f000000) == 0x10000000) all = x & 0x9f00001f, kind = x & 0x9f000000; // ADR, ADRP
            else if ((x & 0xff000010) == 0x54000000) all = kind = x & 0xff00001f;           // B.cond
            else if ((x & 0x7e000000) == 0x34000000) all = x & 0xff00001f, kind = x & 0xff000000; // CBZ
            else if ((x & 0x7e000000) == 0x36000000) all = x & 0xfff8001f, kind = x & 0xfff80000; // TBZ
            else if (memory || add) {
                if (page[rn]) all = x & 0xffc003ff;
                kind = x & 0xffc00000;
            } else if ((x & 0x3b200c00) == 0x38000000) kind = (x & 0xc4c00000) | 0x39000000; // LDUR, an LDR for odd places
            else if ((x & 0x0a000000) == 0x08000000) kind = x & 0xffc00000;               // the other loads and stores
            else if ((x & 0x1f800000) == 0x12800000) kind = x & 0xffe00000;                 // MOV
            else kind = x & 0xffe0fc00;
            if ((x & 0x9f000000) == 0x90000000) page[rd] = true;
            else if ((add && rd != rn) || (memory && x >> 22 & 1)) page[rd] = false;
            s.words[i] = {mix(all), mix(kind)};
            hash = (hash ^ s.words[i].all) * 0x01000193u;
            hash ^= hash >> 15;
        }
        s.hashes[f] = hash;
    }
    return true;
}

// The function that this instruction calls, or goes to at its end.
static int64_t callee(const Studio &s, uint32_t i) {
    auto x = s.code[i];
    if ((x & 0x7c000000) != 0x14000000) return -1;
    auto at = std::lower_bound(s.starts.begin(), s.starts.end(), i + (int32_t(x << 6) >> 6));
    return at >= s.starts.end() - 1 || *at != i + (int32_t(x << 6) >> 6) ? -1 : at - s.starts.begin();
}

// An unaligned instruction (-2) casts no vote. A call to an unknown target (-1) still counts.
static int64_t calls(const Studio &s, const Known &k, uint32_t at) {
    auto pair = std::lower_bound(k.pairs.begin(), k.pairs.end(), at, [](const Pair &p, uint32_t at) { return p.was < at; });
    if (pair == k.pairs.end() || pair->was != at) return -2;
    return callee(s, s.starts[k.found] + pair->is);
}

static uint32_t neighbour(const Studio &s, size_t f, int d) {
    auto at = int64_t(f) + d;
    return at < 0 || at >= int64_t(s.count()) ? 0 : s.hashes[at];
}

// How far apart two reference functions were, in functions. Their rows of
// neighbours overlap even when none of those neighbours survived unchanged.
static int gapBetween(const Known &a, const Known &b) {
    if (a.address + 4 * a.size == b.address) return 1;
    int gap = 0;
    for (int d = 2; d <= ROUND; ++d) {
        bool same = true;
        for (int i = 1; same && i <= ROUND; ++i)
            if (i != d) same = a.round[2 * i - 1] == b.round[i < d ? 2 * (d - i) - 2 : 2 * (i - d) - 1];
        if (!same) continue;
        if (gap) return 0;
        gap = d;
    }
    return gap;
}

static bool comparable(const Known &k, const Studio &s, int64_t f) {
    return f >= 0 && f < int64_t(s.count()) && s.length(f) <= 2 * k.size + 40 && k.size <= 2 * s.length(f) + 40;
}

// The longest common row of instructions that do the same, rather the same ones.
static float align(const Known &k, const Studio &s, size_t f, std::vector<Pair> *pairs) {
    uint32_t n = k.size, m = s.length(f), start = 0;
    auto here = &s.words[s.starts[f]];
    auto worth = [&](uint32_t i, uint32_t j) {
        return k.words[i].kind != here[j].kind ? 0 : k.words[i].all == here[j].all ? 4 : 1;
    };
    // Both begin alike as a rule, which saves most of the table.
    while (start < n && start < m && worth(start, start) == 4) ++start;
    uint32_t rows = n - start, columns = m - start;
    // Only the winner needs a path through the scores. Keep two rows and one
    // direction per cell for it, even for functions thousands of words long.
    enum Step : uint8_t { Down, Right, Same, Other, Ambiguous };
    std::vector<Step> path(pairs ? size_t(rows) * columns : 0);
    std::vector<uint32_t> below(columns + 1), hereRow(columns + 1);
    for (auto i = rows; i--;) {
        for (auto j = columns; j--;) {
            auto w = worth(start + i, start + j);
            auto skip = std::max(below[j], hereRow[j + 1]);
            auto match = w ? below[j + 1] + w : 0;
            hereRow[j] = std::max(skip, match);
            if (pairs) {
                // Don't take a changed offset if skipping either word fits as well.
                auto &step = path[size_t(i) * columns + j];
                if (match && match >= skip) step = w == 4 ? Same : match > skip ? Other : Ambiguous;
                else step = skip == below[j] ? Down : Right;
            }
        }
        below.swap(hereRow);
    }
    if (pairs) {
        for (uint32_t i = 0; i < start; ++i) pairs->push_back({i, i, true});
        for (uint32_t i = 0, j = 0; i < rows && j < columns;) {
            auto step = path[size_t(i) * columns + j];
            if (step == Same || step == Other) pairs->push_back({start + i, start + j, step == Same});
            if (step != Right) ++i;
            if (step != Down) ++j;
        }
    }
    return (4 * start + below[0]) / (2.f * (n + m));
}

// Three bytes in four letters. Both parts are a multiple of three bytes long, or padded to one.
static const char letters[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
static void print(const void *data, size_t size) {
    auto bytes = (const uint8_t *)data;
    for (size_t i = 0; i < size; i += 3) {
        uint32_t x = bytes[i] << 16 | (i + 1 < size ? bytes[i + 1] << 8 : 0) | (i + 2 < size ? bytes[i + 2] : 0);
        for (int shift = 18; shift >= 0; shift -= 6) putchar(letters[x >> shift & 63]);
    }
}
static bool parse(FILE *file, void *data, size_t size) {
    auto bytes = (uint8_t *)data;
    for (size_t i = 0; i < size; i += 3) {
        uint32_t x = 0;
        for (int k = 0; k < 4; ++k) {
            auto letter = strchr(letters, fgetc(file));
            if (!letter || !*letter) return false;
            x = x << 6 | uint32_t(letter - letters);
        }
        for (size_t k = 0; k < 3 && i + k < size; ++k) bytes[i + k] = x >> (16 - 8 * k);
    }
    return true;
}

static int write(const Studio &s, int count, char **addresses) {
    std::vector<uint32_t> functions;
    for (int i = 0; i < count; ++i) {
        auto at = (strtoul(addresses[i], nullptr, 16) - s.offset) / 4;
        functions.push_back(std::upper_bound(s.starts.begin(), s.starts.end(), at) - s.starts.begin() - 1);
    }
    auto order = [&] {
        std::sort(functions.begin(), functions.end());
        functions.erase(std::unique(functions.begin(), functions.end()), functions.end());
    };
    order();
    // A function with twins is known by who calls it: of its callers three that are the only ones of
    // their kind, rather large ones.
    std::unordered_map<uint32_t, uint32_t> often;
    for (auto h : s.hashes) ++often[h];
    std::unordered_map<uint32_t, std::vector<uint32_t>> callers;
    for (auto f : functions)
        if (often[s.hashes[f]] > 1) callers[f];
    for (uint32_t f = 0; f < s.count(); ++f)
        for (auto i = s.starts[f]; often[s.hashes[f]] == 1 && s.length(f) <= 1000 && i < s.starts[f + 1]; ++i) {
            auto called = callers.find(uint32_t(callee(s, i)));
            if (called != callers.end() && (called->second.empty() || called->second.back() != f)) called->second.push_back(f);
        }
    for (auto &[f, by] : callers) {
        std::sort(by.begin(), by.end(), [&](uint32_t a, uint32_t b) { return s.length(a) > s.length(b); });
        functions.insert(functions.end(), by.begin(), by.begin() + std::min<size_t>(by.size(), 3));
    }
    order();
    for (auto f : functions) {
        uint32_t round[2 * ROUND];
        for (int d = 1; d <= ROUND; ++d) {
            round[2 * d - 2] = neighbour(s, f, -d);
            round[2 * d - 1] = neighbour(s, f, d);
        }
        printf("function %x %x ", s.address(f), s.length(f));
        print(round, sizeof round);
        print(&s.words[s.starts[f]], s.length(f) * sizeof(Word));
        putchar('\n');
    }
    for (uint32_t k = 0; k < functions.size(); ++k)
        for (auto i = s.starts[functions[k]]; i < s.starts[functions[k] + 1]; ++i) {
            auto to = std::lower_bound(functions.begin(), functions.end(), callee(s, i));
            if (to != functions.end() && *to == callee(s, i) && *to != functions[k])
                printf("call %x %x %x\n", s.address(*to), s.address(functions[k]), i - s.starts[functions[k]]);
        }
    return 0;
}

int main(int argc, char **argv) {
    Studio s;
    if (argc > 3 && !strcmp(argv[1], "--write")) return load(argv[2], s) ? write(s, argc - 3, argv + 3) : 1;
    auto table = argc == 3 && load(argv[1], s) ? fopen(argv[2], "r") : nullptr;
    if (!table) return 1;
    std::vector<Known> known;
    // Function rows can be added independently. Their positions change at a merge.
    std::unordered_map<uint32_t, uint32_t> index;
    for (char kind[16]; fscanf(table, "%15s", kind) == 1;) {
        if (uint32_t to, by, at; !strcmp(kind, "call")) {
            if (fscanf(table, "%x %x %x", &to, &by, &at) != 3 || !index.count(to) || !index.count(by)) return 1;
            if (at >= known[index[by]].size) return 1;
            known[index[to]].callers.push_back({by, at});
            known[index[by]].callees.push_back({to, at});
            continue;
        }
        if (strcmp(kind, "function")) { // what follows is for layout.py
            if (fscanf(table, "%*[^\n]") == EOF) break;
            continue;
        }
        Known k = {};
        if (fscanf(table, "%x %x ", &k.address, &k.size) != 2 || k.size > 1 << 20) return 1;
        k.words.resize(k.size);
        if (!parse(table, k.round, sizeof k.round) || !parse(table, k.words.data(), k.size * sizeof(Word))) return 1;
        if (!index.emplace(k.address, known.size()).second) return 1;
        known.push_back(k);
    }
    fclose(table);
    std::sort(known.begin(), known.end(), [](const Known &a, const Known &b) { return a.address < b.address; });
    for (uint32_t i = 0; i < known.size(); ++i) index[known[i].address] = i;

    // How often each function is there in just the same form. One that is there once tells most.
    std::unordered_map<uint32_t, uint32_t> often;
    for (auto h : s.hashes) ++often[h];
    // A row votes once per occurrence, divided among the functions it belongs to.
    struct Row { std::vector<uint32_t> in; uint32_t owners = 0, last = 0; };
    std::unordered_map<uint64_t, Row> rows;
    // Most rows in Studio aren't in the reference. Test one bit before a map lookup.
    std::vector<bool> possible(1 << 22);
    std::vector<std::vector<Row *>> wanted(known.size());
    auto row = [](const Word *w) {
        uint64_t h = 0;
        for (int i = 0; i < 5; ++i) h = (h ^ w[i].all) * 0x9e3779b97f4a7c15, h ^= h >> 29;
        return h;
    };
    std::unordered_map<uint32_t, std::vector<uint32_t>> near;
    for (uint32_t k = 0; k < known.size(); ++k) {
        for (auto h : known[k].round) near[h];
        for (uint32_t i = 0; i + 5 <= known[k].size; ++i) {
            auto &r = rows[row(&known[k].words[i])];
            if (r.last == k + 1) continue;
            r.last = k + 1;
            ++r.owners;
            wanted[k].push_back(&r);
        }
    }
    for (auto &[key, r] : rows)
        if (r.owners < 32) possible[key % possible.size()] = true;
    for (uint32_t f = 0; f < s.count(); ++f) {
        auto n = near.find(s.hashes[f]);
        if (n != near.end() && often[s.hashes[f]] <= 4) n->second.push_back(f);
        for (auto i = s.starts[f]; i + 5 <= s.starts[f + 1]; ++i) {
            auto key = row(&s.words[i]);
            if (!possible[key % possible.size()]) continue;
            auto r = rows.find(key);
            if (r != rows.end() && r->second.owners < 32) r->second.in.push_back(f);
        }
    }
    // Count only one reference function's candidates at a time.
    std::vector<float> votes(s.count());
    for (uint32_t i = 0; i < known.size(); ++i) {
        auto &k = known[i];
        std::vector<uint32_t> touched;
        auto vote = [&](uint32_t f, float v) {
            if (!comparable(k, s, f)) return;
            if (!votes[f]) touched.push_back(f);
            votes[f] += v;
        };
        for (int j = 0; j < 2 * ROUND; ++j) {
            int d = j % 2 ? j / 2 + 1 : -j / 2 - 1;
            for (auto f : near[k.round[j]])
                for (int64_t at = int64_t(f) - d - 2; at <= int64_t(f) - d + 2; ++at)
                    if (at >= 0 && at < int64_t(s.count())) vote(at, 2.f / often[k.round[j]]);
        }
        for (auto r : wanted[i])
            for (auto f : r->in) vote(f, 1.f / r->owners);
        std::vector<std::pair<float, uint32_t>> first;
        for (auto f : touched) {
            first.push_back({votes[f] / (20 + k.size + s.length(f)), f});
            votes[f] = 0;
        }
        size_t limit = std::min<size_t>(first.size(), 24);
        std::partial_sort(first.begin(), first.begin() + limit, first.end(), std::greater<>());
        first.resize(limit);
        float best = 0, second = 0, own = 0;
        uint32_t found = 0;
        for (auto [v, f] : first) {
            // How many of the neighbours are here too. A rare one counts for more, and twins side by
            // side are told apart by those just as far away as they were.
            float round = 0, whole = 0;
            for (int i = 0; i < 2 * ROUND; ++i) {
                auto h = k.round[i];
                auto n = often.find(h);
                float weight = n == often.end() ? .5f : 1.f / n->second;
                whole += weight;
                if (n == often.end()) continue;
                bool near = false;
                for (int e = -ROUND - 8; !near && e <= ROUND + 8; ++e) near = e && neighbour(s, f, e) == h;
                round += neighbour(s, f, i % 2 ? i / 2 + 1 : -i / 2 - 1) == h ? weight : near ? weight / 2 : 0;
            }
            float context = whole ? round / whole : 0;
            // A runner-up farther behind cannot affect either decision.
            if (2.f * std::min(s.length(f), k.size) / (s.length(f) + k.size) + context < best - .25f) continue;
            float alone = align(k, s, f, nullptr), score = alone + context;
            if (score > best) second = best, best = score, own = alone, found = f;
            else second = std::max(second, score);
        }
        // Its own code and its neighbours each count for 1. Where the neighbours are new, a longer
        // function that nothing else comes close to will do.
        bool clear = own > .55f && k.size >= 12 && best - second > .25f;
        k.found = clear || (best >= 1 && best - second >= .1f) ? int64_t(found) : -1;
        if (k.found >= 0) k.alike = align(k, s, found, &k.pairs);
        else {
            if (own >= .7f) k.byBody = found;
            // Even a close runner-up can be ruled out by a unique exact body
            // together with three independently identified callees.
            if (k.callees.size() >= 3 && own > .4f &&
                (best - second >= .1f || (own == 1 && often[s.hashes[found]] == 1))) k.byCalls = found;
        }
    }
    // Of the others, those that their callers agree on, all but one in five, and those that lie
    // beside a known one and do the same as before.
    for (bool more = true; more;) {
        more = false;
        for (auto &k : known) {
            if (k.found >= 0 && (k.alike >= .7f || k.agreed >= 3)) continue;
            int64_t found = -1;
            int agreed = 0, said = 0;
            std::unordered_map<int64_t, int> votes;
            std::unordered_map<int64_t, int64_t> callers;
            for (auto [by, at] : k.callers) {
                auto &caller = known[index.at(by)];
                if (caller.found < 0) continue;
                auto to = calls(s, caller, at);
                if (to == -2) continue;
                auto [it, first] = callers.emplace(caller.found, to);
                if (!first && it->second != to) it->second = -1;
            }
            for (auto [by, to] : callers) {
                if (to >= 0 && ++votes[to] > agreed) agreed = votes[to], found = to;
                ++said;
            }
            if (said && 5 * agreed < 4 * said) continue;
            if (k.found >= 0) {
                if (found == k.found) k.agreed = agreed;
                continue;
            }
            for (int d = -1; found == -1 && d <= 1; d += 2) {
                auto index = &k - known.data() + d;
                if (index < 0 || index >= long(known.size()) || known[index].found < 0) continue;
                auto &beside = known[index];
                if (d < 0 ? beside.address + 4 * beside.size != k.address : k.address + 4 * k.size != beside.address) continue;
                int64_t f = beside.found - d;
                if (f < 0 || f >= int64_t(s.count()) || s.length(f) != k.size) continue;
                auto here = &s.words[s.starts[f]];
                if (std::equal(k.words.begin(), k.words.end(), here, [](Word a, Word b) { return a.kind == b.kind; })) found = f;
            }
            if (!comparable(k, s, found)) continue;
            k.found = found;
            k.agreed = agreed;
            k.alike = align(k, s, found, &k.pairs);
            more = true;
        }
    }
    // A large caller can change more than its callees. Count one majority
    // vote per target, even for twenty calls to the allocator, and at most
    // one from the other direction. Don't feed these back into the caller pass.
    for (auto &k : known) {
        if (k.alike >= .7f || k.agreed >= 3 || k.callees.size() < 2) continue;
        bool missing = k.found < 0;
        if (missing) {
            if (k.byCalls < 0) continue;
            k.found = k.byCalls;
            k.alike = align(k, s, k.found, &k.pairs);
        }
        std::unordered_map<int64_t, int> targets;
        for (auto [to, at] : k.callees) {
            auto &target = known[index.at(to)];
            if (target.found < 0 || target.alike < .7f) continue;
            auto called = calls(s, k, at);
            if (called >= 0) targets[target.found] += called == target.found ? 1 : -1;
        }
        int agreed = 0;
        for (auto [to, balance] : targets) agreed += balance > 0;
        int votes = agreed + (k.agreed && k.alike >= .5f);
        if (votes >= 3 && 5 * agreed >= 4 * int(targets.size())) k.agreed = votes;
        else if (missing) k.found = -1, k.pairs.clear();
    }
    // Two known functions can bracket an edited one. A single neighbour
    // can only break a tie between already similar bodies.
    for (auto &k : known) {
        if (k.found >= 0) continue;
        int64_t left = -1, right = -1;
        for (auto p = &k; p != known.data();) {
            const auto &a = *--p;
            if (a.found < 0 || a.alike < .7f) continue;
            if (auto d = gapBetween(a, k)) left = a.found + d;
            break;
        }
        for (auto p = &k + 1; p != known.data() + known.size(); ++p) {
            if (p->found < 0 || p->alike < .7f) continue;
            if (auto d = gapBetween(k, *p)) right = p->found - d;
            break;
        }
        auto f = left == right ? left : k.byBody;
        if ((f != left && f != right) || !comparable(k, s, f)) continue;
        k.alike = align(k, s, f, &k.pairs);
        if (k.alike >= (left == right ? .6f : .7f)) k.found = f;
    }
    // Two reference functions cannot both own the same address. Leave ties out.
    std::unordered_map<int64_t, Known *> owner;
    for (auto &k : known) {
        if (k.found < 0) continue;
        auto [it, fresh] = owner.emplace(k.found, &k);
        auto &other = it->second;
        if (fresh || !other) continue;
        if (k.alike > other->alike) other = &k;
        else if (k.alike == other->alike) other = nullptr;
    }
    for (auto &k : known) {
        if (k.found < 0) {
            if (k.byBody >= 0 && !owner.count(k.byBody)) printf("candidate %x %x\n", k.address, s.address(k.byBody));
            continue;
        }
        if (owner[k.found] != &k) continue;
        printf("function %x %x %x %x %x %x\n", k.address, s.offset + s.starts[k.found] * 4, k.size, s.length(k.found), int(k.alike * 1000), k.agreed);
        for (size_t p = 0; p < k.pairs.size();) {
            auto q = p + 1;
            while (q < k.pairs.size() && k.pairs[q].same == k.pairs[p].same && k.pairs[q].was - k.pairs[p].was == q - p && k.pairs[q].is - k.pairs[p].is == q - p) ++q;
            printf("%s %x %x %zx\n", k.pairs[p].same ? "same" : "other", k.address + k.pairs[p].was * 4,
                   s.offset + (s.starts[k.found] + k.pairs[p].is) * 4, q - p);
            p = q;
        }
    }
}
