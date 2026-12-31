/* Small blocks of which a few stay for long: how much memory the heap takes for them. Then eight threads at once,
 * which free each other's blocks and look whether anybody has written into them. Then many blocks at once, all freed again.
 *   x86_64-w64-mingw32-gcc -O2 -o heap.exe heap.c */
#include <windows.h>
#include <stdio.h>

enum { KEPT = 20000, ROUND = 60000, BURST = 1000000 };
static HANDLE heap;
static BYTE *volatile shared[4096];
static LONG broken;

static double taken(void)
{
    MEMORY_BASIC_INFORMATION m;
    double sum = 0;
    for (BYTE *at = 0; VirtualQuery(at, &m, sizeof(m)); at = (BYTE *)m.BaseAddress + m.RegionSize)
        if (m.State == MEM_COMMIT && m.Type == MEM_PRIVATE) sum += m.RegionSize;
    return sum / 1048576;
}

static BYTE *get(unsigned n)
{
    unsigned size = 24 + n % 5 * 16;
    BYTE *p = HeapAlloc(heap, 0, size);
    memset(p, size, size);
    return p;
}

static void put(BYTE *p)
{
    if (!p) return;
    for (unsigned i = 0, size = *p; i < size; i++) if (p[i] != size) { InterlockedIncrement(&broken); break; }
    HeapFree(heap, 0, p);
}

static DWORD WINAPI worker(void *seed)
{
    unsigned n = (UINT_PTR)seed * 7919 + 1;
    for (int i = 0; i < 3000000; i++) { n = n * 1664525 + 1013904223; put(InterlockedExchangePointer((void *volatile *)&shared[n >> 20], get(n >> 7))); }
    return 0;
}

int main(void)
{
    static BYTE *kept[KEPT], *now[ROUND], *many[BURST];
    heap = HeapCreate(0, 0, 0);
    double before = taken();
    for (int round = 1, at = 0; round <= 24; round++)
    {
        for (int i = 0; i < ROUND; i++) now[i] = get(i);
        for (int i = 0; i < ROUND; i++)
            if (i % 40) put(now[i]);
            else { put(kept[at % KEPT]); kept[at++ % KEPT] = now[i]; }
        if (round % 4 == 0) printf("round %d: %.1f MB\n", round, taken() - before);
    }
    for (int i = 0; i < KEPT; i++) put(kept[i]);
    printf("all but the last blocks free: %.1f MB\n", taken() - before);
    HANDLE t[8];
    DWORD start = GetTickCount();
    for (UINT_PTR i = 0; i < 8; i++) t[i] = CreateThread(0, 0, worker, (void *)i, 0, 0);
    WaitForMultipleObjects(8, t, TRUE, INFINITE);
    printf("eight threads: %lu ms, %ld blocks broken, heap %s, %.1f MB\n", GetTickCount() - start, broken, HeapValidate(heap, 0, 0) ? "whole" : "BROKEN", taken() - before);
    for (int step = 1; step <= 7919; step += 7918)  /* in order, then scattered */
    {
        for (int i = 0; i < BURST; i++) many[i] = get(i);
        double full = taken() - before;
        for (long long i = 0; i < BURST; i++) put(many[i * step % BURST]);
        printf("a million blocks: %.1f MB, all freed again: %.1f MB\n", full, taken() - before);
    }
    start = GetTickCount();
    for (int i = 0; i < 20000000; i++) HeapFree(heap, 0, HeapAlloc(heap, 0, 40));
    printf("one block taken and freed: %.0f ns\n", (GetTickCount() - start) / 20.0);
    return broken || !HeapValidate(heap, 0, 0);
}
