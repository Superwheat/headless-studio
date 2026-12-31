/* The first program that wants the root certificates reads them for all that come meanwhile. Here it is killed on the way,
 * and the others have to get theirs all the same (patch 0072). Wine let them wait for ever, with every program that came later:
 * no https by Windows' own means any more in the whole session.
 *   x86_64-w64-mingw32-gcc -O2 -municode -o roots.exe roots.c -lcrypt32
 *   wine roots.exe        (in a Wine session of its own) */
#include <windows.h>
#include <wincrypt.h>
#include <stdio.h>

enum { ROUNDS = 60, OTHERS = 3, LIMIT = 8000 };

static int count(void)
{
    HCERTSTORE all = CertOpenSystemStoreW(0, L"ROOT");
    const CERT_CONTEXT *one = NULL;
    int n = 0;
    while (all && (one = CertEnumCertificatesInStore(all, one))) n++;
    if (all) CertCloseStore(all, 0);
    return n;
}

/* A program that waits for `go` and then counts them. */
static HANDLE start(const WCHAR *self, HANDLE ready, HANDLE go)
{
    STARTUPINFOW with = {sizeof with};
    PROCESS_INFORMATION made;
    WCHAR line[MAX_PATH + 64];
    swprintf(line, ARRAYSIZE(line), L"\"%ls\" %llu %llu", self, (ULONG64)ready, (ULONG64)go);
    if (!CreateProcessW(self, line, NULL, NULL, TRUE, CREATE_NO_WINDOW, NULL, NULL, &with, &made)) return NULL;
    CloseHandle(made.hThread);
    WaitForSingleObject(ready, INFINITE);
    return made.hProcess;
}

int wmain(int argc, WCHAR **argv)
{
    if (argc > 2)
    {
        SetEvent((HANDLE)_wcstoui64(argv[1], NULL, 10));
        WaitForSingleObject((HANDLE)_wcstoui64(argv[2], NULL, 10), INFINITE);
        return count();
    }
    SECURITY_ATTRIBUTES shared = {sizeof shared, NULL, TRUE};
    HANDLE ready = CreateEventW(&shared, FALSE, FALSE, NULL), first = CreateEventW(&shared, TRUE, FALSE, NULL), then = CreateEventW(&shared, TRUE, FALSE, NULL);
    WCHAR self[MAX_PATH];
    int i, early = 0, stuck = 0, fewer = 0, all = 0;
    GetModuleFileNameW(NULL, self, MAX_PATH);
    for (i = 0; i < ROUNDS && stuck < 5; i++)
    {
        HANDLE one = start(self, ready, first), others[OTHERS];
        DWORD code, waits = 0;
        for (int k = 0; k < OTHERS; k++) others[k] = start(self, ready, then);
        SetEvent(first), Sleep(1), SetEvent(then), Sleep(i % 30 * 3);
        GetExitCodeProcess(one, &code), early += code == STILL_ACTIVE;
        TerminateProcess(one, 1), WaitForSingleObject(one, INFINITE), CloseHandle(one);
        WaitForMultipleObjects(OTHERS, others, TRUE, LIMIT);
        for (int k = 0; k < OTHERS; k++)
        {
            GetExitCodeProcess(others[k], &code);
            if (code == STILL_ACTIVE) waits++, TerminateProcess(others[k], 1), WaitForSingleObject(others[k], INFINITE);
            else all = max(all, (int)code), fewer += !code || (int)code < all;
            CloseHandle(others[k]);
        }
        ResetEvent(first), ResetEvent(then), stuck += waits != 0;
    }
    int left = count();
    printf("%d of %d killed before their end, %d times the others waited for ever\n", early, i, stuck);
    printf("%d certificates, %d programs got fewer, %d at the end\n", all, fewer, left);
    printf(stuck || fewer || !all || left != all ? "WRONG\n" : "all good\n");
    return stuck || fewer || !all || left != all;
}
