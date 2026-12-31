/* Threads that all make the heap allocate and release groups of small blocks, and between two groups free a larger block
 * and take one of that size again at once (patch 0074). The mark of a new group was set without the heap's lock. The block
 * before it, freed and in use again at that moment, then counted as free, and its memory was handed out twice.
 *   x86_64-w64-mingw32-gcc -O2 -o groups.exe groups.c
 *   wine groups.exe [SECONDS] */
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>

enum { THREADS = 24, GROUPS = 48, LARGE = 12, BIG = 2504 };  /* a group of blocks of 72 bytes is as large */
static HANDLE heap;
static volatile LONG stop, broken, groups;

static void put(BYTE *p, unsigned size, BYTE what)
{
    if (!p) return;
    for (unsigned i = 0; i < size; i += 8) if (p[i] != what) { InterlockedIncrement(&broken); break; }
    HeapFree(heap, 0, p);
}

static BYTE *get(unsigned size, BYTE what)
{
    BYTE *p = HeapAlloc(heap, 0, size);
    if (p) memset(p, what, size);
    return p;
}

static DWORD WINAPI worker(void *seed)
{
    BYTE *little[GROUPS * 31], *larger[LARGE], me = (UINT_PTR)seed + 1;
    unsigned at = 0;
    for (int i = 0; i < LARGE; i++) larger[i] = get(BIG, me);
    while (!stop) {
        for (int i = 0; i < GROUPS * 31; i++) {
            little[i] = get(72, me);
            if (i % 31) continue;
            put(larger[at % LARGE], BIG, me);
            larger[at++ % LARGE] = get(BIG, me);
        }
        for (int i = 0; i < GROUPS * 31; i++) put(little[i], 72, me);
        InterlockedExchangeAdd(&groups, GROUPS);
    }
    /* the blocks stay, so that the heap is looked at with them in use */
    return 0;
}

int main(int count, char **args)
{
    int seconds = count > 1 ? atoi(args[1]) : 20, bad = 0;
    for (int round = 0; round < 5 * seconds; round++)
    {
        HANDLE t[THREADS];
        heap = HeapCreate(0, 0, 0);
        stop = 0;
        for (UINT_PTR i = 0; i < THREADS; i++) t[i] = CreateThread(0, 0, worker, (void *)i, 0, 0);
        Sleep(200);
        stop = 1;
        WaitForMultipleObjects(THREADS, t, TRUE, INFINITE);
        for (int i = 0; i < THREADS; i++) CloseHandle(t[i]);
        if (!HeapValidate(heap, 0, 0)) { bad++; printf("round %d: the heap is broken\n", round); fflush(stdout); }
        else HeapDestroy(heap);
    }
    printf("%ld groups, %ld blocks broken, heap broken in %d of %d rounds\n", groups, broken, bad, 5 * seconds);
    return broken || bad;
}
