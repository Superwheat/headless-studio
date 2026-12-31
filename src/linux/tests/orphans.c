/* A program ends while a stopped thread holds a lock that its clean-up wants (patch 0067): each has to end at once, with its
 * own code. Windows ends it as well, with a code of its own.
 *   x86_64-w64-mingw32-gcc -O2 -o orphans.exe orphans.c -lsynchronization
 *   wine orphans.exe */
#define _WIN32_WINNT 0x0a00
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>

static SRWLOCK lock = SRWLOCK_INIT;
static CONDITION_VARIABLE changed = CONDITION_VARIABLE_INIT;
static CRITICAL_SECTION section;
static volatile LONG word, held;
static int way;

static void WINAPI clean(void *arg)
{
    LONG zero = 0;
    printf("cleaning, "), fflush(stdout);
    if (way == 0) AcquireSRWLockExclusive(&lock);
    if (way == 1) AcquireSRWLockShared(&lock);
    if (way == 2) SleepConditionVariableCS(&changed, &section, INFINITE);
    if (way == 3) WaitOnAddress(&word, &zero, sizeof zero, INFINITE);
    if (way == 4) EnterCriticalSection(&section);
    if (way == 5) WaitOnAddress(&word, &zero, sizeof zero, 100);
    if (way == 6) WakeByAddressAll((void *)&word), WakeAllConditionVariable(&changed);
}
static DWORD WINAPI holder(void *arg)
{
    AcquireSRWLockExclusive(&lock);
    if (way != 2) EnterCriticalSection(&section);
    held = 1;
    Sleep(INFINITE);
    return 0;
}

int main(int argc, char **argv)
{
    static const char *const ways[] = {"SRW lock", "SRW lock, shared", "condition variable", "address", "critical section",
                                       "address for 100 ms", "wake"};
    int wrong = 0;
    setvbuf(stdout, NULL, _IONBF, 0);
    if (argc > 1)
    {
        way = atoi(argv[1]);
        InitializeCriticalSection(&section);
        CreateThread(NULL, 0, holder, NULL, 0, NULL);
        FlsSetValue(FlsAlloc(clean), &way);
        while (!held) Sleep(1);
        ExitProcess(77);
    }
    for (int i = 0; i < 7; i++)
    {
        STARTUPINFOA start = {sizeof start};
        PROCESS_INFORMATION p;
        char self[MAX_PATH], line[MAX_PATH + 8];
        DWORD code = 0, began;
        GetModuleFileNameA(NULL, self, sizeof self);
        sprintf(line, "\"%s\" %d", self, i);
        if (!CreateProcessA(NULL, line, NULL, NULL, TRUE, 0, NULL, NULL, &start, &p)) return 2;
        began = GetTickCount();
        if (WaitForSingleObject(p.hProcess, 5000)) TerminateProcess(p.hProcess, 1), WaitForSingleObject(p.hProcess, 5000);
        GetExitCodeProcess(p.hProcess, &code);
        printf("%s: code %lx after %lu ms\n", ways[i], code, GetTickCount() - began);
        wrong += code != 77;
    }
    printf("%d wrong\n", wrong);
    return wrong;
}
