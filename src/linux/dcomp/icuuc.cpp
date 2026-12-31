// Renium's window imports one function of Windows' ICU. Wine's own icuuc.dll would bring 9 MB of it and 31 MB of data.
extern "C" __declspec(dllexport) int u_strlen(const wchar_t *s) { const wchar_t *e = s; while (*e) ++e; return static_cast<int>(e - s); }
