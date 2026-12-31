/* 24 threads allocate from three heaps while another compacts them without a pause (patch 0049), and look whether their
 * blocks still hold what they wrote. Each thread leaves a few blocks; what the heaps keep beside them is printed.
 *   x86_64-w64-mingw32-gcc -O2 -o rest.exe rest.c -lpsapi */
#include <windows.h>
#include <psapi.h>
#include <stdint.h>
#include <stdio.h>
static SIZE_T used(void)
{
    PROCESS_MEMORY_COUNTERS_EX d = {sizeof d};
    GetProcessMemoryInfo(GetCurrentProcess(), (void *)&d, sizeof d);
    return d.PrivateUsage >> 10;
}

static HANDLE heaps[3];
static volatile LONG stop, failed, packs;
static LONG64 packed;
static uint32_t step(uint32_t *s)
{
    *s = *s * 1664525u + 1013904223u;
    return *s >> 8;
}

static DWORD WINAPI pack(void *x)
{
    while (!stop) {
        LARGE_INTEGER a, b;
        QueryPerformanceCounter(&a);
        HeapCompact(GetProcessHeap(), 0);
        if (packs % 4 == 0) HeapCompact(heaps[1], 0);
        QueryPerformanceCounter(&b);
        packed += b.QuadPart - a.QuadPart;
        packs++;
        if (packs % 16 == 0) Sleep(1);
    }
    return 0;
}

static DWORD WINAPI churn(void *x)
{
    HANDLE t = 0;
    while (!stop) {
        HANDLE h = HeapCreate(0, 0, 0);
        void *p[40];
        for (int i = 0; i < 40; i++) p[i] = HeapAlloc(h, 0, 700 * i + 1);
        for (int i = 0; i < 40; i += 2) HeapFree(h, 0, p[i]);
        HeapDestroy(h);
    }
    return 0;
}

static DWORD WINAPI run(void *arg)
{
    uint32_t s = (uint32_t)(uintptr_t)arg * 7919 + 1234;
    unsigned char *p[256] = {0}, tag[256];
    size_t n[256] = {0};
    HANDLE h[256];
    int me = (int)(uintptr_t)arg;
    for (int i = 0; i < 30000 && !failed; i++) {
        int j = step(&s) % 256;
        if (p[j]) {
            for (size_t k = 0; k < n[j]; k += n[j] > 4096 ? 509 : 13)
                if (p[j][k] != tag[j]) {
                    failed = 1;
                    return 2;
                }
            if (p[j][n[j] - 1] != tag[j] || !HeapFree(h[j], 0, p[j])) {
                failed = 2;
                return 3;
            }
        }
        int big = step(&s) % 400 == 0;
        n[j] = big ? 200000 + step(&s) % 900000 : (step(&s) & ((1u << (4 + step(&s) % 11)) - 1)) + 1;
        tag[j] = me * 31 + i;
        h[j] = heaps[step(&s) % 3];
        if (!(p[j] = HeapAlloc(h[j], step(&s) % 8 ? 0 : HEAP_ZERO_MEMORY, n[j]))) {
            failed = 3;
            return 4;
        }
        memset(p[j], tag[j], n[j]);
        if (step(&s) % 16 == 0) {
            size_t m = n[j] / 2 + step(&s) % 3000 + 1;
            unsigned char *q = HeapReAlloc(h[j], 0, p[j], m);
            if (!q) {
                failed = 4;
                return 5;
            }
            for (size_t k = 0; k < min(m, n[j]); k += 13)
                if (q[k] != tag[j]) {
                    failed = 5;
                    return 6;
                }
            p[j] = q;
            n[j] = m;
            memset(q, tag[j], m);
        }
    }
    for (int j = 0; j < 256; j++)
        if (p[j] && j % 64) HeapFree(h[j], 0, p[j]); /* 4 of each thread stay */
    return 0;
}

int main(void)
{
    heaps[0] = GetProcessHeap();
    heaps[1] = HeapCreate(0, 0, 0);
    heaps[2] = HeapCreate(0, 0, 0);
    printf("start %zu KiB\n", used());
    for (int round = 0; round < 3; round++) {
        HANDLE t[24], c, d;
        stop = 0;
        packs = 0;
        packed = 0;
        c = CreateThread(0, 0, pack, 0, 0, 0);
        d = CreateThread(0, 0, churn, 0, 0, 0);
        DWORD at = GetTickCount();
        for (int i = 0; i < 24; i++) t[i] = CreateThread(0, 0, run, (void *)(uintptr_t)(i + 24 * round), 0, 0);
        DWORD w = WaitForMultipleObjects(24, t, TRUE, 40000), ms = GetTickCount() - at;
        stop = 1;
        if (w || WaitForSingleObject(c, 9000) || WaitForSingleObject(d, 9000)) {
            puts("STUCK");
            return 9;
        }
        if (failed) {
            printf("FAILED %ld\n", failed);
            return 1;
        }
        for (int i = 0; i < 24; i++) CloseHandle(t[i]);
        for (int i = 0; i < 3; i++)
            if (!HeapValidate(heaps[i], 0, 0)) {
                puts("INVALID");
                return 2;
            }
        LARGE_INTEGER f, a, b;
        QueryPerformanceFrequency(&f);
        SIZE_T before = used();
        QueryPerformanceCounter(&a);
        HeapCompact(GetProcessHeap(), 0);
        QueryPerformanceCounter(&b);
        SIZE_T after = used();
        QueryPerformanceCounter(&a);
        HeapCompact(GetProcessHeap(), 0);
        LARGE_INTEGER e;
        QueryPerformanceCounter(&e);
        for (int i = 0; i < 3; i++)
            if (!HeapValidate(heaps[i], 0, 0)) {
                puts("INVALID after");
                return 2;
            }
        printf("round %d: %lu ms, %ld compactions of %.2f ms, at rest %zu -> %zu KiB, again %.2f ms\n", round, ms,
               packs, packs ? packed * 1e3 / f.QuadPart / packs : 0., before, after,
               (e.QuadPart - a.QuadPart) * 1e3 / f.QuadPart);
        fflush(stdout);
    }
    puts("pack passed");
    return 0;
}
