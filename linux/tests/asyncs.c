/* Many threads begin, cancel and drop reads and waits on sockets and pipes in a random order, end in the middle of them,
 * and so do whole processes. Wine's server keeps a list of what is still open; is it damaged once, the server loops for
 * ever and every program of that Wine stands still. Best with a server built with -fsanitize=address.
 *   x86_64-w64-mingw32-gcc -O2 -o asyncs.exe asyncs.c -lws2_32 -lmswsock ; asyncs.exe [SECONDS] [THREADS] [PROCESSES] */
#define _WIN32_WINNT 0x0a00
#include <winsock2.h>
#include <mswsock.h>
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>

enum { SPOTS = 48 };
static HANDLE spot[SPOTS], port, childs[8];
static LONG kind[SPOTS], done[16];
static volatile LONG stop;
static SRWLOCK lock[SPOTS];  /* nobody closes what another one is just using: that would be a mistake of the program */
static struct sockaddr_in at[SPOTS];
static const char *const names[] = {"new", "read", "write", "cancel", "cancel own", "close", "poll", "thread ends", "thread killed", "accept", "copy", "folder", "sync read"};

static unsigned next(unsigned *s) { *s ^= *s << 13; *s ^= *s >> 17; return *s ^= *s << 5; }
static OVERLAPPED *over(int event)
{
    /* kept for good: the system writes into it whenever it likes */
    char *p = HeapAlloc(GetProcessHeap(), HEAP_ZERO_MEMORY, sizeof(OVERLAPPED) + 64);
    if (event) ((OVERLAPPED *)p)->hEvent = CreateEventW(NULL, TRUE, FALSE, NULL);
    return (OVERLAPPED *)p;
}
static void put(int i, HANDLE h, int k)
{
    HANDLE old; LONG was;
    AcquireSRWLockExclusive(&lock[i]); old = spot[i]; was = kind[i]; spot[i] = h; kind[i] = k;
    if (old) { if (was == 1) closesocket((SOCKET)old); else CloseHandle(old); }
    ReleaseSRWLockExclusive(&lock[i]);
}

static void make(int i, unsigned *s)
{
    static LONG count; WCHAR name[64]; HANDLE h, c; SOCKET k; int n = sizeof(at[i]); struct sockaddr_in a = {AF_INET}; unsigned r = next(s);
    if (r % 3)
    {
        a.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        k = WSASocketW(AF_INET, r % 3 == 1 ? SOCK_DGRAM : SOCK_STREAM, 0, NULL, 0, WSA_FLAG_OVERLAPPED);
        bind(k, (void *)&a, sizeof(a)); getsockname(k, (void *)&at[i], &n);
        if (r % 3 == 2) listen(k, 5);
        if (r & 16) CreateIoCompletionPort((HANDLE)k, port, 1, 0);
        return put(i, (HANDLE)k, 1);
    }
    swprintf(name, 64, L"\\\\.\\pipe\\asyncs-%lx-%lx", GetCurrentProcessId(), InterlockedIncrement(&count));
    h = CreateNamedPipeW(name, PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED, 0, 2, 256, 256, 0, NULL);
    if (r & 32) ConnectNamedPipe(h, over(r & 64));
    if (r & 16) CreateIoCompletionPort(h, port, 1, 0);
    c = CreateFileW(name, GENERIC_READ | GENERIC_WRITE, 0, NULL, OPEN_EXISTING, r & 128 ? FILE_FLAG_OVERLAPPED : 0, NULL);
    put(i, h, 2); put(next(s) % SPOTS, c, r & 128 ? 2 : 3);
}

static DWORD WINAPI work(void *seed)
{
    unsigned s = (unsigned)(ULONG_PTR)seed | 1; BYTE key[256] = {0};
    while (!stop)
    {
        unsigned r = next(&s), o = next(&s) % 100; int i = next(&s) % SPOTS, j, what = o < 14 ? 0 : o < 40 ? 1 : o < 52 ? 2 : o < 62 ? 3 : o < 66 ? 4 : o < 74 ? 5 : o < 80 ? 6 : o < 86 ? 7 : o < 87 ? 8 : o < 92 ? 9 : o < 95 ? 10 : o < 98 ? 11 : 12;
        HANDLE h; LONG k; DWORD n, f = 0; ULONG_PTR u; OVERLAPPED *v; SOCKET c = 0, d = 0; int leave = 0, away = 0;
        InterlockedIncrement(&done[what]);
        if (what == 0) { make(i, &s); continue; }
        if (what == 5) { put(i, NULL, 0); continue; }
        if (what == 7 || what == 8)
        {
            CloseHandle(CreateThread(NULL, 0, work, (void *)(ULONG_PTR)next(&s), 0, NULL));
            if (what == 7) return 0;
            TerminateThread(GetCurrentThread(), 0);
        }
        if (what == 11)
        {
            h = CreateFileW(L"C:\\windows\\temp", FILE_LIST_DIRECTORY, 7, NULL, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED, NULL);
            ReadDirectoryChangesW(h, over(0) + 1, 32, r & 1, FILE_NOTIFY_CHANGE_FILE_NAME, NULL, over(1), NULL); put(i, h, 2); continue;
        }
        if (what == 12) { if (r & 1) SleepEx(1, TRUE); else GetQueuedCompletionStatus(port, &n, &u, &v, 1); continue; }
        AcquireSRWLockShared(&lock[i]); h = spot[i]; k = kind[i];
        if (h) switch (what)
        {
        case 1: v = over(r & 1); if (k == 1) { WSABUF b = {32, (char *)(v + 1)}; WSARecv((SOCKET)h, &b, 1, &n, &f, v, NULL); } else if (k == 2) ReadFile(h, v + 1, 32, NULL, v); break;
        case 2: v = over(r & 1); if (k == 1) { WSABUF b = {16, (char *)key}; j = next(&s) % SPOTS; WSASendTo((SOCKET)h, &b, 1, &n, 0, (void *)&at[j], sizeof(at[j]), v, NULL); } else if (k == 2) WriteFile(h, key, r & 2 ? 16 : 250, NULL, v); break;
        case 3: CancelIoEx(h, NULL); break;
        case 4: CancelIo(h); break;
        case 6:
        {
            WSAPOLLFD p[4]; int held[4];
            for (j = 0; j < 4; j++) { int q = held[j] = next(&s) % SPOTS; p[j].fd = INVALID_SOCKET; p[j].events = POLLIN; if (!TryAcquireSRWLockShared(&lock[q])) held[j] = -1; else if (kind[q] == 1) p[j].fd = (SOCKET)spot[q]; }
            WSAPoll(p, 4, r % 8); for (j = 0; j < 4; j++) if (held[j] >= 0) ReleaseSRWLockShared(&lock[held[j]]);
            break;
        }
        case 9:
            if (k != 1) break;
            c = WSASocketW(AF_INET, SOCK_STREAM, 0, NULL, 0, WSA_FLAG_OVERLAPPED); v = over(r & 1); AcceptEx((SOCKET)h, c, v + 1, 0, 32, 32, &n, v);
            if (r & 2) { u_long one = 1; d = WSASocketW(AF_INET, SOCK_STREAM, 0, NULL, 0, WSA_FLAG_OVERLAPPED); ioctlsocket(d, FIONBIO, &one); connect(d, (void *)&at[i], sizeof(at[i])); }
            leave = r & 4; break;
        case 10: { HANDLE child = childs[r % 8], copy; if (child && DuplicateHandle(GetCurrentProcess(), h, child, &copy, 0, FALSE, DUPLICATE_SAME_ACCESS)) away = r & 8; break; }
        }
        ReleaseSRWLockShared(&lock[i]);
        if (leave) closesocket(c);  /* the others stay as they are: before it is connected nobody may use it */
        if (d) put(next(&s) % SPOTS, (HANDLE)d, 1);
        if (away) put(i, NULL, 0);
    }
    return 0;
}

int main(int argc, char **argv)
{
    int seconds = argc > 1 ? atoi(argv[1]) : 30, threads = argc > 2 ? atoi(argv[2]) : 8, processes = argc > 3 ? atoi(argv[3]) : 3, i, ended = 0; WSADATA w; DWORD start = GetTickCount(), worst = 0; char line[MAX_PATH + 64];
    WSAStartup(0x202, &w); port = CreateIoCompletionPort(INVALID_HANDLE_VALUE, NULL, 0, 0); GetModuleFileNameA(NULL, line, MAX_PATH); sprintf(line + strlen(line), " %d %d 0", seconds, threads);
    for (i = 0; i < threads; i++) CloseHandle(CreateThread(NULL, 0, work, (void *)(ULONG_PTR)(GetCurrentProcessId() * 7919 + i * 104729 + start), 0, NULL));
    if (!processes) { while (GetTickCount() - start < seconds * 1000u) Sleep(50); stop = 1; ExitProcess(0); }
    while (GetTickCount() - start < seconds * 1000u)
    {
        STARTUPINFOA si = {sizeof(si)}; PROCESS_INFORMATION pi; DWORD t = GetTickCount();
        i = rand() % processes;
        if (childs[i]) { HANDLE c = childs[i]; TerminateProcess(c, 0); WaitForSingleObject(c, INFINITE); childs[i] = NULL; ended++; Sleep(20); CloseHandle(c); }
        if (CreateProcessA(NULL, line, NULL, NULL, FALSE, 0, NULL, NULL, &si, &pi)) { CloseHandle(pi.hThread); childs[i] = pi.hProcess; }
        t = GetTickCount() - t; if (t > worst) worst = t;
        Sleep(rand() % 400);
    }
    stop = 1; for (i = 0; i < processes; i++) if (childs[i]) TerminateProcess(childs[i], 0);
    for (i = 0; i < (int)(sizeof(names) / sizeof(*names)); i++) printf("%s %ld, ", names[i], done[i]);
    printf("%d processes ended, the slowest change took %lu ms\n", ended, worst); fflush(stdout);
    ExitProcess(0);
}
