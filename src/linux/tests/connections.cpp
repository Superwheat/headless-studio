// Asks for the list of TCP connections while 800 of them are being made. Wine's server counts them and then writes them down;
// one that was made in between ended it, and every program with it (patches/wine/0036).
// x86_64-w64-mingw32-g++-posix -O2 -static -o connections.exe connections.cpp -lws2_32 -liphlpapi
#include <winsock2.h>
#include <iphlpapi.h>
#include <stdio.h>
#include <vector>

int main() {
    WSADATA data; WSAStartup(0x202, &data);
    sockaddr_in at{AF_INET}; at.sin_addr.s_addr = htonl(INADDR_LOOPBACK); int size = sizeof at;
    SOCKET door = socket(AF_INET, SOCK_STREAM, 0);
    bind(door, (sockaddr*)&at, size); getsockname(door, (sockaddr*)&at, &size);
    listen(door, 1);  // Full after two: the others wait until the system tries them again a second later, on its own
    for (int i = 0; i < 800; i++) {
        SOCKET s = socket(AF_INET, SOCK_STREAM, 0); u_long on = 1; ioctlsocket(s, FIONBIO, &on);
        connect(s, (sockaddr*)&at, size);
    }
    listen(door, 4096);
    std::vector<char> room(1 << 20); auto table = (MIB_TCPTABLE_OWNER_PID*)room.data();
    unsigned asked = 0, failed = 0, first = 0, last = 0, wrong = 0, steps = 0;
    for (DWORD start = GetTickCount(); GetTickCount() - start < 5000; asked++) {
        DWORD bytes = room.size();
        if (GetExtendedTcpTable(table, &bytes, FALSE, AF_INET, TCP_TABLE_OWNER_PID_CONNECTIONS, 0)) { failed++; continue; }
        unsigned mine = 0;
        for (DWORD i = 0; i < table->dwNumEntries; i++) {
            auto& row = table->table[i];
            wrong += row.dwState != MIB_TCP_STATE_ESTAB;
            mine += row.dwOwningPid == GetCurrentProcessId() && row.dwRemotePort == at.sin_port;
        }
        if (!asked) first = mine;
        steps += mine != last; last = mine;
    }
    printf("asked %u times, %u failed; connections %u, then %u in %u steps; %u wrong rows\n", asked, failed, first, last, steps, wrong);
    return !(last == 800 && !failed && !wrong);
}
