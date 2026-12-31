/* Functions of Wine with a large frame, on a stack that grows as it is used (patch 0070). In Renium Studio's main loop
 * and its tasks have such stacks. The second page lay behind the guard page, and the program was gone without a word.
 *   x86_64-w64-mingw32-gcc -O2 -o grows.exe grows.c -lgdi32
 *   wine grows.exe */
#include <windows.h>
#include <stdio.h>

static int CALLBACK font(const LOGFONTW *font, const TEXTMETRICW *metric, DWORD type, LPARAM count)
{
    ++*(int *)count;
    return 1;
}

static DWORD WINAPI list(void *arg)
{
    static LOGFONTW every = { .lfCharSet = DEFAULT_CHARSET };
    NT_TIB *tib = (NT_TIB *)NtCurrentTeb();
    MEMORY_BASIC_INFORMATION all;
    int fonts = 0;
    DWORD old;
    char *guard = (char *)(((ULONG_PTR)&fonts & ~0xfffull) - 0x1000), *low;

    /* As in Renium: one page in use, a guard page, the rest only reserved */
    VirtualQuery(&fonts, &all, sizeof(all));
    low = (char *)all.AllocationBase + 0x2000;
    if (!VirtualFree(low, guard - low, MEM_DECOMMIT)) return GetLastError();
    if (!VirtualProtect(guard, 0x1000, PAGE_READWRITE | PAGE_GUARD, &old)) return GetLastError();
    tib->StackLimit = guard + 0x1000;

    EnumFontFamiliesExW(arg, &every, font, (LPARAM)&fonts, 0);
    printf("%d fonts, the stack grew by %d pages\n", fonts, (int)((guard + 0x1000 - (char *)tib->StackLimit) / 0x1000));
    return 0;
}

int main(void)
{
    HANDLE thread = CreateThread(NULL, 0, list, CreateCompatibleDC(0), 0, NULL);
    DWORD code;
    WaitForSingleObject(thread, INFINITE);
    GetExitCodeThread(thread, &code);
    printf("%s (%lu)\n", code ? "BAD" : "ok", code);
    return code;
}
