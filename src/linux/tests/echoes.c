/* A program closes an ICMP handle while an answer is still outstanding, and then uses the memory of that answer for something
 * else (patch 0069). Windows ends the request before the handle is gone. Wine wrote the answer there after its time was up.
 * 192.0.2.1 belongs to nobody, so nothing answers. The last lines are ordinary echoes, which have to go on working.
 *   x86_64-w64-mingw32-gcc -O2 -o echoes.exe echoes.c -liphlpapi -lws2_32
 *   wine echoes.exe */
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <winternl.h>
#include <iphlpapi.h>
#include <icmpapi.h>
#include <stdio.h>
#include <stdlib.h>

enum { WAYS = 5, ROUNDS = 12, ROOM = 256, LIMIT = 700 };
static const char *const ways[] = {"event", "function", "event, closed by another thread", "event, about when its time is up", "eight at once"};
static volatile LONG called;

static void WINAPI answered(void *arg, IO_STATUS_BLOCK *io, ULONG more) { InterlockedIncrement(&called); }
static DWORD WINAPI closer(void *icmp) { return IcmpCloseHandle(icmp); }
/* new handles take the lowest free number, so the number of the 200th one grows with every handle that is left behind */
static ULONG_PTR handles(void)
{
    HANDLE h[200];
    ULONG_PTR top = 0;
    for (int i = 0; i < 200; i++) h[i] = CreateEventW(NULL, 0, 0, NULL), top = max(top, (ULONG_PTR)h[i] / 4);
    for (int i = 0; i < 200; i++) CloseHandle(h[i]);
    return top;
}
static double now(void)
{
    LARGE_INTEGER a, f;
    QueryPerformanceCounter(&a), QueryPerformanceFrequency(&f);
    return 1000.0 * a.QuadPart / f.QuadPart;
}
static BOOL ask(HANDLE icmp, HANDLE event, void *reply, DWORD limit, const char *to)
{
    char data[32] = "echo";
    BOOL function = !event;
    DWORD n = IcmpSendEcho2(icmp, event, function ? (FARPROC)(void *)answered : NULL, NULL, inet_addr(to), data, sizeof data, NULL, reply, ROOM, limit);
    return n || GetLastError() == ERROR_IO_PENDING;
}

int main(void)
{
    int bad = 0;
    ULONG_PTR before = 0, after = 0;
    for (int way = 0; way < WAYS; way++)
    {
        BYTE *replies[ROUNDS][8];
        HANDLE events[ROUNDS][8];
        double longest = 0;
        int each = way == 4 ? 8 : 1, late = 0, refused = 0, unset = 0;
        called = 0;
        for (int i = 0; i < ROUNDS; i++)
        {
            HANDLE icmp = IcmpCreateFile();
            for (int k = 0; k < each; k++)
            {
                replies[i][k] = VirtualAlloc(NULL, ROOM, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
                events[i][k] = way == 1 ? NULL : CreateEventW(NULL, TRUE, FALSE, NULL);
                refused += !ask(icmp, events[i][k], replies[i][k], way == 3 ? 20 : LIMIT, "192.0.2.1");
            }
            if (way == 3) Sleep(i % 5 ? 15 + i % 8 : 0);
            double start = now();
            if (way == 2)
            {
                HANDLE t = CreateThread(NULL, 0, closer, icmp, 0, NULL);
                WaitForSingleObject(t, INFINITE), CloseHandle(t);
            }
            else IcmpCloseHandle(icmp);
            if (now() - start > longest) longest = now() - start;
            /* the memory is the program's own again */
            for (int k = 0; k < each; k++) memset(replies[i][k], 0xDB, ROOM);
        }
        for (int i = 0; i < 20; i++) SleepEx(LIMIT / 10, TRUE);
        for (int i = 0; i < ROUNDS; i++)
            for (int k = 0; k < each; k++)
            {
                int wrong = 0;
                for (int b = 0; b < ROOM; b++) wrong += replies[i][k][b] != 0xDB;
                late += wrong != 0;
                if (events[i][k]) unset += WaitForSingleObject(events[i][k], 0) != WAIT_OBJECT_0, CloseHandle(events[i][k]);
                VirtualFree(replies[i][k], 0, MEM_RELEASE);
            }
        if (way == 1) unset = ROUNDS - called;
        printf("%-34s %3d late writes, %3d never told, %3d refused, longest close %.1f ms\n", ways[way], late, unset, refused, longest);
        fflush(stdout);
        bad += late || refused || unset;
        *(way ? &after : &before) = handles();
    }
    printf("%d more handles after the last than after the first\n", (int)(after - before)), bad += after > before + 80; /* Windows keeps some for its thread pool */

    BYTE reply[ROOM];
    ICMP_ECHO_REPLY *r = (void *)reply;
    HANDLE icmp = IcmpCreateFile(), event = CreateEventW(NULL, TRUE, FALSE, NULL);
    char data[32] = "echo";
    DWORD n = IcmpSendEcho(icmp, inet_addr("127.0.0.1"), data, sizeof data, NULL, reply, ROOM, 1000);
    printf("waiting echo: %lu answers, status %lu\n", n, r->Status), bad += n != 1 || r->Status;
    for (int function = 0; function < 2; function++)
    {
        int good = 0;
        for (int i = 0; i < 200; i++)
        {
            memset(reply, 0, sizeof reply), called = 0, ResetEvent(event);
            if (!ask(icmp, function ? NULL : event, reply, 1000, "127.0.0.1")) continue;
            if (function) for (int k = 0; k < 100 && !called; k++) SleepEx(10, TRUE);
            else WaitForSingleObject(event, 1000);
            good += IcmpParseReplies(reply, ROOM) == 1 && !r->Status && !memcmp(r->Data, "echo", 4);
        }
        printf("echo with %s: %d of 200\n", function ? "a function" : "an event", good), bad += good != 200;
    }
    memset(reply, 0, sizeof reply), ResetEvent(event), ask(icmp, event, reply, 100, "192.0.2.1");
    n = WaitForSingleObject(event, 2000);
    printf("nobody answers: %s, status %lu\n", n ? "never told" : "told", r->Status), bad += n || r->Status != IP_REQ_TIMED_OUT;
    IcmpCloseHandle(icmp);
    printf(bad ? "%d WRONG\n" : "all good\n", bad);
    return bad != 0;
}
