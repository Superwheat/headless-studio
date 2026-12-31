/* HeapCompact gives pages of zeros back (patch 0053), here without a pause, while threads fill and clear pages, read pipes
 * and sockets into empty buffers, start and end, get suspended, raise exceptions and use much of their stacks. Each looks
 * whether what it wrote is still there. First it prints what 64 MiB of zeros take before and after.
 *   x86_64-w64-mingw32-gcc -O2 -o zeros.exe zeros.c -lpsapi -lws2_32
 *   wine zeros.exe [SECONDS] */
#include <winsock2.h>
#include <windows.h>
#include <psapi.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#define PAGE 4096
#define THROWN 0xe0001234

static volatile LONG stop, wrong, fills, reads, threads, suspends;

#define WRONG(...) (InterlockedIncrement(&wrong) < 20 ? printf("wrong: " __VA_ARGS__) : 0)

static size_t used(void)
{
    PROCESS_MEMORY_COUNTERS m = {sizeof m};
    GetProcessMemoryInfo(GetCurrentProcess(), &m, sizeof m);
    return m.WorkingSetSize >> 10;
}

static double now(void)
{
    LARGE_INTEGER f, t;
    QueryPerformanceFrequency(&f);
    QueryPerformanceCounter(&t);
    return t.QuadPart * 1e3 / f.QuadPart;
}

static uint32_t step(uint32_t *s)
{
    *s = *s * 1664525u + 1013904223u;
    return *s >> 8;
}

static void *pages(size_t count)
{
    return VirtualAlloc(0, count * PAGE, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
}

/* Data of the program itself, which has numbers in its file. */
static uint64_t data[256 * 512] __attribute__((aligned(PAGE))) = {[0 ... 256 * 512 - 1] = 9};

/* Pages go between zeros and a number all over. One thread does it in the program's data. */
static DWORD WINAPI fill(void *arg)
{
    static __thread BYTE state[1024];
    uint32_t s = (uint32_t)(uintptr_t)arg * 7919 + 5;
    uint64_t *all = arg ? pages(1024) : data;
    unsigned count = arg ? 1024 : ARRAYSIZE(data) / 512;
    if (!arg) memset(data, 0, sizeof data);
    while (!stop) {
        unsigned i = step(&s) % count;
        uint64_t *p = all + i * 512, value = state[i] ? ((uint64_t)i << 32) + state[i] : 0;
        for (int k = 0; k < 512; k++) if (p[k] != value) return WRONG("page %u has %llx, not %llx\n", i, p[k], value);
        state[i] = state[i] ? 0 : 1 + step(&s) % 250;
        value = state[i] ? ((uint64_t)i << 32) + state[i] : 0;
        for (int k = 0; k < 512; k++) p[k] = value;
        InterlockedIncrement(&fills);
    }
    return 0;
}

/* One number in an empty page, like an entry of a large table. */
static DWORD WINAPI sparse(void *arg)
{
    static __thread uint32_t is[4096];
    uint32_t s = (uint32_t)(uintptr_t)arg + 77, *all = pages(4096);
    while (!stop) {
        unsigned i = step(&s) % 4096;
        if (all[i * 1024 + 700] != is[i]) return WRONG("entry %u is %u, not %u\n", i, all[i * 1024 + 700], is[i]);
        all[i * 1024 + 700] = is[i] = step(&s) % 3 ? 0 : step(&s);
    }
    return 0;
}

/* A read waits in an empty page until something comes. */
static DWORD WINAPI pipes(void *arg)
{
    static __thread char out[2 * PAGE];
    uint32_t s = (uint32_t)(uintptr_t)arg + 3;
    char name[64], *p = pages(4);
    OVERLAPPED o = {.hEvent = CreateEventA(0, 1, 0, 0)};
    sprintf(name, "\\\\.\\pipe\\zeros-%lu-%u", GetCurrentProcessId(), s);
    HANDLE in = CreateNamedPipeA(name, PIPE_ACCESS_INBOUND | FILE_FLAG_OVERLAPPED, PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE, 1, 65536, 65536, 0, 0);
    HANDLE to = CreateFileA(name, GENERIC_WRITE, 0, 0, OPEN_EXISTING, 0, 0);
    while (!stop) {
        DWORD n = 0;
        memset(p, 0, 4 * PAGE);
        ReadFile(in, p + PAGE, sizeof out, 0, &o);
        Sleep(step(&s) % 4);
        memset(out, 1 + step(&s) % 100, sizeof out);
        WriteFile(to, out, sizeof out, &n, 0);
        if (!GetOverlappedResult(in, &o, &n, 1) || n != sizeof out) return WRONG("pipe: %lu bytes, error %lu\n", n, GetLastError());
        if (memcmp(p + PAGE, out, sizeof out)) return WRONG("pipe\n");
        InterlockedIncrement(&reads);
    }
    return 0;
}

static DWORD WINAPI sender(void *to)
{
    char out[PAGE];
    for (int i = 0; !stop; i++) {
        memset(out, 1 + i % 100, sizeof out);
        if (send((SOCKET)to, out, sizeof out, 0) <= 0) break;
        if (i % 3 == 0) Sleep(1);
    }
    closesocket((SOCKET)to);
    return 0;
}

static DWORD WINAPI sockets(void *arg)
{
    SOCKET door = socket(AF_INET, SOCK_STREAM, 0), in = socket(AF_INET, SOCK_STREAM, 0);
    struct sockaddr_in at = {.sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    int size = sizeof at;
    char *p = pages(4);
    WSAOVERLAPPED o = {.hEvent = WSACreateEvent()};
    bind(door, (void *)&at, sizeof at);
    getsockname(door, (void *)&at, &size);
    listen(door, 1);
    connect(in, (void *)&at, sizeof at);
    CreateThread(0, 0, sender, (void *)accept(door, 0, 0), 0, 0);
    for (int i = 0; !stop; i++) {
        memset(p, 0, 4 * PAGE);
        for (DWORD have = 0, n, flags = 0; have < PAGE; have += n) {
            WSABUF b = {PAGE - have, p + 2 * PAGE + have};
            WSARecv(in, &b, 1, 0, &flags, &o, 0);
            if (!WSAGetOverlappedResult(in, &o, &n, 1, &flags) || !n) return stop ? 0 : WRONG("socket: %d\n", WSAGetLastError());
        }
        for (int k = 0; k < PAGE; k++) if (p[2 * PAGE + k] != 1 + i % 100) return WRONG("socket byte %d\n", k);
        InterlockedIncrement(&reads);
    }
    closesocket(in);
    return 0;
}

static __attribute__((noinline)) int deep(int n)
{
    volatile char c[4000];
    memset((void *)c, n, sizeof c);
    int r = n ? deep(n - 1) : 0;
    for (int i = 0; i < 4000; i += 99) if (c[i] != (char)n) return WRONG("stack at %d\n", n);
    return r + c[5];
}

static DWORD WINAPI once(void *arg)
{
    char *p = pages(4);
    if (p[2 * PAGE]) WRONG("new page\n");
    p[2 * PAGE] = 1;
    deep((uintptr_t)arg % 60);
    if (p[2 * PAGE] != 1) WRONG("page of a thread\n");
    VirtualFree(p, 0, MEM_RELEASE);
    InterlockedIncrement(&threads);
    return 0;
}

static DWORD WINAPI starter(void *arg)
{
    for (uintptr_t i = 0; !stop;) {
        HANDLE h[8];
        for (int k = 0; k < 8; k++) h[k] = CreateThread(0, 0, once, (void *)i++, 0, 0);
        WaitForMultipleObjects(8, h, 1, INFINITE);
        for (int k = 0; k < 8; k++) CloseHandle(h[k]);
    }
    return 0;
}

static LONG CALLBACK handler(EXCEPTION_POINTERS *e)
{
    DWORD code = e->ExceptionRecord->ExceptionCode;
    return code == THROWN || code == STATUS_GUARD_PAGE_VIOLATION ? EXCEPTION_CONTINUE_EXECUTION : EXCEPTION_CONTINUE_SEARCH;
}

static DWORD WINAPI thrower(void *arg)
{
    char *p = pages(4);
    while (!stop) {
        DWORD old;
        RaiseException(THROWN, 0, 0, 0);
        VirtualProtect(p + PAGE, PAGE, PAGE_READWRITE | PAGE_GUARD, &old);
        p[PAGE + 4] = 1;
        if (p[PAGE + 4] != 1) return WRONG("guard page\n");
        memset(p, 0, 4 * PAGE);
        deep(200);
    }
    return 0;
}

static DWORD WINAPI sleeper(void *arg)
{
    HANDLE never = CreateEventA(0, 0, 0, 0);
    while (!stop) {
        double t = now();
        WaitForSingleObject(never, 5);
        Sleep(3);
        if (now() - t < 6) WRONG("8 ms took %.2f\n", now() - t);
    }
    return 0;
}

static HANDLE running[3];

static DWORD WINAPI suspender(void *arg)
{
    for (int i = 0; !stop; i++) {
        CONTEXT c = {.ContextFlags = CONTEXT_FULL};
        SuspendThread(running[i % 3]);
        GetThreadContext(running[i % 3], &c);
        Sleep(i % 2);
        ResumeThread(running[i % 3]);
        InterlockedIncrement(&suspends);
        Sleep(1);
    }
    return 0;
}

int main(int count, char **args)
{
    static DWORD (WINAPI *const what[])(void *) = {fill, sparse, pipes, fill, fill, fill, sparse, sparse, pipes, sockets, sockets, starter, starter, thrower, thrower, sleeper, sleeper};
    HANDLE h[ARRAYSIZE(what)], other;
    WSADATA wsa;
    int passes = 0;
    double all = 0, longest = 0;
    char *p = pages(64 << 8);

    WSAStartup(0x202, &wsa);
    AddVectoredExceptionHandler(1, handler);
    memset(p, 1, 64 << 20);
    memset(p, 0, 64 << 20);
    for (int i = 0; i < 64; i++) p[(i << 20) + 5000] = i + 1;
    size_t before = used();
    HeapCompact(GetProcessHeap(), 0);
    printf("64 MiB of zeros: %zu KiB before, %zu after\n", before, used());
    for (int i = 0; i < 64; i++) if (p[(i << 20) + 5000] != i + 1) WRONG("mark %d\n", i);

    for (uintptr_t i = 0; i < ARRAYSIZE(what); i++) h[i] = CreateThread(0, 0, what[i], (void *)i, 0, 0);
    memcpy(running, h, sizeof running);
    other = CreateThread(0, 0, suspender, 0, 0, 0);
    for (double end = now() + 1000 * (count > 1 ? atoi(args[1]) : 20); now() < end && !wrong; passes++) {
        double t = now();
        HeapCompact(GetProcessHeap(), 0);
        t = now() - t;
        all += t;
        longest = max(longest, t);
        Sleep(1);
    }
    stop = 1;
    WaitForSingleObject(other, 5000);
    for (int i = 0; i < ARRAYSIZE(what); i++) if (WaitForSingleObject(h[i], 5000)) WRONG("thread %d does not end\n", i);
    printf("%ld pages filled, %ld reads, %ld threads, %ld times suspended\n", fills, reads, threads, suspends);
    printf("%d calls of %.2f ms, the longest %.2f, %ld wrong\n", passes, all / passes, longest, wrong);
    return wrong != 0;
}
