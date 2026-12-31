// A release library serves different Studio builds. Read the tables from
// layout.py once, before the first global that names a place in Studio.
struct PreparedLayout {
    std::vector<Move> moves;
    std::vector<std::pair<uintptr_t, int>> fields, slots;
    std::vector<std::string> missing;
};

static PreparedLayout readLayout() {
    Dl_info image;
    dladdr((void *)readLayout, &image);
    std::ifstream in(std::string(image.dli_fname) + ".layout");
    PreparedLayout result;
    std::string kind, name;
    uintptr_t lo, hi;
    int number;
    while (in >> kind) {
        if (kind == "move" && in >> lo >> hi >> number) result.moves.push_back({lo, hi, number});
        else if (kind == "slot" && in >> lo >> number) result.slots.emplace_back(lo, number);
        else if (kind == "field" && in >> lo >> number) result.fields.emplace_back(lo, number);
        else if (kind == "missing" && in >> name) result.missing.push_back(name);
        else if (kind == "end" && !result.moves.empty()) return result;
        else break;
    }
    fputs("Missing or incomplete studio.dylib.layout. Prepare Studio again.\n", stderr);
    _exit(1);
}

[[clang::no_destroy]] const auto prepared = readLayout();
const auto &moves = prepared.moves;
int at(uintptr_t place, int was) {
    for (auto m : prepared.fields) if (m.first == place) return m.second;
    return was;
}
#ifdef RENIUM_LAZY_VIEW
int slot(int was) {
    for (auto m : prepared.slots) if (m.first == uintptr_t(was)) return m.second;
    return was;
}
#endif
bool lacks(const char *name) {
    return std::find(prepared.missing.begin(), prepared.missing.end(), name) != prepared.missing.end();
}
