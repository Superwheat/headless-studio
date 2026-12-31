/* Four threads take an entry from an interlocked list and put it back, four put pages in, take one out and free it (patch
 * 0064). Run it on fewer processors than threads. Then one often stops between its look at the top entry and the look
 * into it, and the page is gone when it goes on. Windows repeats its look and tells no exception handler. Wine told them
 * all, and built by clang it then ended the program with a write to a wrong address (patch 0065).
 *   x86_64-w64-mingw32-gcc -O2 -o slist.exe slist.c
 *   taskset -c 0,1 wine slist.exe [SECONDS] */
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>

static SLIST_HEADER list;
static volatile LONG stop, faults, wrong, freed;

static LONG CALLBACK seen(EXCEPTION_POINTERS *e)
{
    if (e->ExceptionRecord->ExceptionCode == EXCEPTION_ACCESS_VIOLATION) InterlockedIncrement(&faults);
    return EXCEPTION_CONTINUE_SEARCH;
}

/* 1 is in the list, 0 taken out */
static void put(SLIST_ENTRY *e)
{
    if (InterlockedExchange(&((LONG *)e)[9], 1)) InterlockedIncrement(&wrong);
    InterlockedPushEntrySList(&list, e);
}

static SLIST_ENTRY *take(void)
{
    SLIST_ENTRY *e = InterlockedPopEntrySList(&list);
    if (e && InterlockedExchange(&((LONG *)e)[9], 0) != 1) InterlockedIncrement(&wrong);
    return e;
}

static DWORD WINAPI look(void *arg)
{
    SLIST_ENTRY *e;
    while (!stop) if ((e = take())) put(e);
    return 0;
}

static DWORD WINAPI change(void *arg)
{
    SLIST_ENTRY *e;
    while (!stop) {
        put(VirtualAlloc(0, 4096, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE));
        if (!(e = take())) continue;
        InterlockedIncrement(&freed);
        if (!VirtualFree(e, 0, MEM_RELEASE)) InterlockedIncrement(&wrong);
    }
    return 0;
}

int main(int count, char **args)
{
    HANDLE t[8];
    InitializeSListHead(&list);
    AddVectoredExceptionHandler(1, seen);
    for (int i = 0; i < 8; i++) t[i] = CreateThread(0, 0, i % 2 ? look : change, 0, 0, 0);
    Sleep(1000 * (count > 1 ? atoi(args[1]) : 10));
    stop = 1;
    if (WaitForMultipleObjects(8, t, TRUE, 20000)) wrong++;
    printf("%ld pages freed, %ld wrong, a handler heard of %ld faults\n", freed, wrong, faults);
    return wrong || faults;
}
