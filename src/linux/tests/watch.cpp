// watch.cpp FOLDER [N]: changes below a watched folder are told, however deep, in what was there before as well as in what comes, and not
// after it has gone. Then a folder with N others in it: how long the watch takes to begin, and when an edit in each is heard.
// x86_64-w64-mingw32-g++ -O2 -municode -static -o watch.exe watch.cpp
#include <windows.h>
#include <stdio.h>
#include <string>
using std::wstring;
static int bad;
static double now() { LARGE_INTEGER t, f; QueryPerformanceCounter(&t); QueryPerformanceFrequency(&f); return 1e3 * t.QuadPart / f.QuadPart; }
static void write(const wstring& p) { HANDLE f = CreateFileW(p.c_str(), GENERIC_WRITE, 7, 0, OPEN_ALWAYS, 0, 0); DWORD n; SetFilePointer(f, 0, 0, FILE_END); if (!WriteFile(f, "x", 1, &n, 0)) { wprintf(L"no %ls\n", p.c_str()); bad++; } CloseHandle(f); }
static void remove_all(const wstring& p) {
    WIN32_FIND_DATAW d; HANDLE h = FindFirstFileW((p + L"\\*").c_str(), &d);
    if (h != INVALID_HANDLE_VALUE) { do { wstring n = d.cFileName; if (n == L"." || n == L"..") continue; if (d.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) remove_all(p + L"\\" + n); else DeleteFileW((p + L"\\" + n).c_str()); } while (FindNextFileW(h, &d)); FindClose(h); }
    RemoveDirectoryW(p.c_str());
}
struct Watch {
    HANDLE dir; OVERLAPPED o = {}; DWORD buffer[16384]; wstring heard;
    Watch(const wstring& p) { dir = CreateFileW(p.c_str(), FILE_LIST_DIRECTORY, 7, 0, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED, 0); o.hEvent = CreateEventW(0, 1, 0, 0); ask(); }
    ~Watch() { CancelIo(dir); DWORD n; GetOverlappedResult(dir, &o, &n, 1); CloseHandle(dir); CloseHandle(o.hEvent); }
    void ask() { if (!ReadDirectoryChangesW(dir, buffer, sizeof buffer, 1, FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_LAST_WRITE, 0, &o, 0)) { wprintf(L"no watch, %lu\n", GetLastError()); bad++; } }
    bool hear(DWORD ms) {
        DWORD n = 0; if (WaitForSingleObject(o.hEvent, ms) || !GetOverlappedResult(dir, &o, &n, 0)) return false;
        for (char* p = (char*)buffer; n;) { auto i = (FILE_NOTIFY_INFORMATION*)p; heard += L"\n" + wstring(1, L"?+-~<>"[i->Action]) + wstring(i->FileName, i->FileNameLength / 2) + L"\n"; if (!i->NextEntryOffset) break; p += i->NextEntryOffset; }
        ask(); return true;
    }
    void expect(const wchar_t* what, std::initializer_list<const wchar_t*> all, const wchar_t* never = 0) {
        double t = now(); auto done = [&] { for (auto a : all) if (heard.find(L"\n" + wstring(a) + L"\n") == wstring::npos) return false; return true; };
        while (!done() && now() - t < 2000) hear(100);
        while (never && hear(300)) {}
        bool ok = done() && !(never && heard.find(never) != wstring::npos); if (!ok) bad++;
        for (size_t i; (i = heard.find(L"\n\n")) != wstring::npos;) heard.replace(i, 2, L" "); for (auto& c : heard) if (c == L'\n') c = L' ';
        wprintf(L"%ls %ls:%ls\n", ok ? L"ok  " : L"BAD ", what, heard.c_str()); heard.clear();
    }
};
int wmain(int c, wchar_t** v) {
    setvbuf(stdout, 0, _IONBF, 0);
    wstring t = wstring(v[1]) + L"\\watched", out = wstring(v[1]) + L"\\outside"; int n = c > 2 ? _wtoi(v[2]) : 2000; remove_all(t); remove_all(out);
    for (auto p : {L"", L"\\a", L"\\a\\b", L"\\a\\b\\c"}) CreateDirectoryW((t + p).c_str(), 0); write(t + L"\\a\\b\\c\\x.txt");
    {
        Watch w(t); write(t + L"\\a\\b\\c\\x.txt"); w.expect(L"an edit three folders down", {L"~a\\b\\c\\x.txt"});
        for (auto p : {L"\\n", L"\\n\\m", L"\\n\\m\\o"}) CreateDirectoryW((t + p).c_str(), 0); write(t + L"\\n\\m\\o\\y.txt"); w.expect(L"new folders in each other", {L"+n", L"+n\\m", L"+n\\m\\o", L"+n\\m\\o\\y.txt"});
        write(t + L"\\n\\m\\o\\y.txt"); w.expect(L"an edit in them", {L"~n\\m\\o\\y.txt"});
        MoveFileW((t + L"\\n").c_str(), (t + L"\\r").c_str()); w.expect(L"another name", {L"<n", L">r"}); write(t + L"\\r\\m\\o\\y.txt"); w.expect(L"an edit under it", {L"~r\\m\\o\\y.txt"});
        MoveFileW((t + L"\\a\\b").c_str(), out.c_str()); w.expect(L"a folder goes", {L"-a\\b"}); write(out + L"\\c\\x.txt"); w.expect(L"and is not heard any more", {}, L"x.txt");
        MoveFileW(out.c_str(), (t + L"\\r\\back").c_str()); w.expect(L"and comes back elsewhere", {L"+r\\back"}); write(t + L"\\r\\back\\c\\x.txt"); w.expect(L"and is heard", {L"~r\\back\\c\\x.txt"});
        Watch* below = new Watch(t + L"\\r\\back"); write(t + L"\\r\\back\\c\\x.txt"); below->expect(L"a second watch inside", {L"~c\\x.txt"}); w.expect(L"and the first", {L"~r\\back\\c\\x.txt"}); delete below; write(t + L"\\r\\back\\c\\x.txt"); w.expect(L"which goes on when the second ends", {L"~r\\back\\c\\x.txt"});
        remove_all(t + L"\\r"); w.expect(L"all of it deleted", {L"-r\\m\\o\\y.txt", L"-r\\m\\o", L"-r"});
    }
    for (int i = 0; i < n; i++) { wstring d = t + L"\\" + std::to_wstring(i / 100); if (!(i % 100)) CreateDirectoryW(d.c_str(), 0); CreateDirectoryW((d + L"\\" + std::to_wstring(i % 100)).c_str(), 0); }
    double at = now(); Watch* w = new Watch(t); double began = now() - at; wstring last = std::to_wstring((n - 1) / 100) + L"\\99\\z.txt", first = L"0\\0\\z.txt"; int tries = 0; at = now();
    for (; w->heard.find(L"\\99\\z.txt") == wstring::npos && now() - at < 10000; tries++) { write(t + L"\\" + last); while (w->hear(5)) {} }
    double full = now() - at; at = now(); delete w; wprintf(L"%d folders: the watch began after %.1f ms, the last folder was heard after %.1f ms (%d edits), it ended after %.1f ms\n", n, began, full, tries, now() - at);
    remove_all(t); wprintf(L"%d bad\n", bad); return bad;
}
