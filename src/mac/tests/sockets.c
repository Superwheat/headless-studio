// When curl is told that a connection is lost, by the same tests as in delivery.rs. The unit tests of
// mac_way.rs build and run this.
#include <arpa/inet.h>
#include <stdio.h>
#define RENIUM_LAZY_VIEW
#define REPLACE(fn) __attribute__((used)) static const void *const fn##Ours = (const void *)local_##fn
#include "../headless/sockets.h"

#define CHECK(what) do { if (!(what)) { printf("sockets.c:%d: %s\n", __LINE__, #what); exit(1); } } while (0)
static const uint64_t SECOND = NSEC_PER_SEC;
static int allowed; // what curl asked of every server, see view.mm
static uint64_t uploaded;
int silenceFor(const char *server, uint64_t *sent) {
    *sent = uploaded;
    return server ? allowed : 0;
}

static int door;
static struct sockaddr_in at;
// A connection on which `text` was sent first, and its other end.
static int begun(const char *text, size_t size, int *other) {
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    CHECK(!connect(fd, (struct sockaddr *)&at, sizeof at));
    *other = accept(door, NULL, NULL);
    fcntl(fd, F_SETFL, O_NONBLOCK);
    CHECK(local_send(fd, text, size, 0) == (ssize_t)size);
    // No second connection for the greeting here.
    while (hellos) {
        struct Hello *hello = hellos;
        hellos = hello->next;
        free(hello);
    }
    return fd;
}
static int greeted(const char *server, int *other) {
    char n = (char)strlen(server), text[99] = {22, 3, 3, 0, n + 13, 1, 0, 0, n + 9, 0, 0, 0, n + 5, 0, n + 3, 0, 0, n}, byte;
    memcpy(text + 18, server, n);
    int fd = begun(text, 18 + n, other);
    CHECK(send(*other, "\x16", 1, 0) == 1);
    CHECK(poll(&(struct pollfd){fd, POLLIN, 0}, 1, 1000) == 1 && recv(fd, &byte, 1, 0) == 1);
    return fd;
}
static struct Quiet *of(int fd) {
    struct Quiet *quiet = quiets;
    while (quiet && quiet->fd != fd) quiet = quiet->next;
    return quiet;
}
static int waitsFor(int fd) { return pollQuiet(&(struct pollfd){fd, POLLIN, 0}, 1, 1); }
// curl has waited for so many seconds and looks again.
static bool lostAfter(int fd, int seconds) {
    of(fd)->waits = false;
    waitsFor(fd);
    of(fd)->since -= seconds * SECOND;
    waitsFor(fd);
    return !of(fd);
}
static int option(int fd, int level, int name) {
    int value = -1;
    CHECK(!getsockopt(fd, level, name, &value, &(socklen_t){sizeof value}));
    return value;
}

static void filesComeAgainOnceCurlWaited(void) {
    static const char *const servers[] = {"c0.rbxcdn.com", "contentdelivery.roblox.com", "assetdelivery.roblox.com", "thumbnails.roblox.com"};
    allowed = 0;
    for (int i = 0; i < 4; i++) {
        int other, fd = greeted(servers[i], &other);
        char byte;
        // Nobody asked for anything.
        struct pollfd rest = {door, POLLIN, 0};
        pollQuiet(&rest, 1, 1);
        of(fd)->since -= 60 * SECOND;
        pollQuiet(&rest, 1, 1);
        // The time begins with the request, and anew with what comes.
        CHECK(!waitsFor(fd) && of(fd) && !lostAfter(fd, 4));
        CHECK(send(other, "x", 1, 0) == 1 && poll(&(struct pollfd){fd, POLLIN, 0}, 1, 1000) == 1 && waitsFor(fd) == 1);
        CHECK(recv(fd, &byte, 1, 0) == 1 && !waitsFor(fd) && of(fd));
        // Not if it is only unread.
        of(fd)->since -= 5 * SECOND;
        CHECK(send(other, "y", 1, 0) == 1 && poll(&(struct pollfd){fd, POLLIN, 0}, 1, 1000) == 1);
        CHECK(waitsFor(fd) == 1 && of(fd) && recv(fd, &byte, 1, 0) == 1);
        // A look at another one says nothing of this one.
        of(fd)->since -= 4 * SECOND;
        pollQuiet(&rest, 1, 0);
        CHECK(of(fd)->waits);
        CHECK(lostAfter(fd, 5) && waitsFor(fd) == 1 && recv(fd, &byte, 1, 0) == 0);
        close(fd);
        close(other);
    }
}

static void aProxyThatDoesNotAnswerIsAskedAgain(void) {
    static const char connect[] = "CONNECT example.com:443 HTTP/1.1\r\n\r\n", socks[] = "\5\1\0\3\13example.com\1\273";
    for (int i = 0; i < 2; i++) {
        int other, fd = i ? begun(socks, sizeof socks - 1, &other) : begun(connect, sizeof connect - 1, &other);
        CHECK(!strcmp(of(fd)->server, "example.com"));
        CHECK(!lostAfter(fd, 9) && lostAfter(fd, 10));
        memset(ended, 0, sizeof ended);
        close(fd);
        close(other);
    }
    static const char signIn[] = "CONNECT auth.roblox.com:443 HTTP/1.1\r\n\r\n";
    int other, fd = begun(signIn, sizeof signIn - 1, &other);
    CHECK(!of(fd) && !option(fd, SOL_SOCKET, SO_KEEPALIVE));
    close(fd);
    close(other);
    fd = greeted("www.roblox.com", &other);
    CHECK(!of(fd) && !option(fd, SOL_SOCKET, SO_KEEPALIVE));
    close(fd);
    close(other);
}

static void othersComeAgainOnlyWhereThatDoesNoHarm(void) {
    int others[6], fd = greeted("groups.roblox.com", &others[0]);
    // One that heard something since, one that only sends, and two that nobody waits for.
    int alive = greeted("groups.roblox.com", &others[1]), sends = greeted("groups.roblox.com", &others[2]);
    int idle = greeted("groups.roblox.com", &others[3]), files = greeted("c0.rbxcdn.com", &others[4]);
    struct pollfd all[] = {{fd, POLLIN, 0}, {alive, POLLIN, 0}, {sends, POLLOUT, 0}};
    pollQuiet(all, 3, 1);
    // Something there must not go out twice.
    allowed = 0;
    of(fd)->since -= 60 * SECOND;
    pollQuiet(all, 3, 1);
    CHECK(of(fd) && option(fd, IPPROTO_TCP, TCP_KEEPCNT) == 25 && option(fd, IPPROTO_TCP, TCP_RXT_CONNDROPTIME) == 30);
    allowed = 10;
    pollQuiet(all, 3, 1);
    CHECK(!of(fd) && !of(idle) && !of(files) && of(alive) && of(sends));
    CHECK(option(alive, IPPROTO_TCP, TCP_KEEPCNT) == 5);
    close(sends);
    // A place on its way has half a minute, also right after questions that got lost. Only after two like
    // it the next has twice as long.
    static const struct { int first[3], after; bool lost; } each[] = {{{30, 30}, 50, false}, {{10, 10, 30}, 29, false}, {{10, 10, 30}, 30, true}};
    int place = greeted("develop.roblox.com", &others[5]);
    allowed = 30;
    // The time begins anew with each large piece of the place, not with what is sent beside it.
    static const char piece[16406];
    waitsFor(place);
    of(place)->since -= 40 * SECOND;
    CHECK(local_send(place, piece, sizeof piece, 0) > 0);
    waitsFor(place);
    CHECK(of(place));
    uint64_t since = of(place)->since;
    CHECK(local_send(place, piece, 9000, 0) > 0 && of(place)->since == since);
    // Small pieces also count when they belong to the upload itself.
    uploaded = 100000;
    CHECK(!lostAfter(place, 31));
    uploaded += 4096;
    CHECK(!lostAfter(place, 31));
    uploaded = 0;
    for (int i = 0; i < 3; i++) {
        memset(ended, 0, sizeof ended);
        for (int j = 0; j < 3 && each[i].first[j]; j++) {
            ended[j].at = clock_gettime_nsec_np(CLOCK_UPTIME_RAW) - 55 * SECOND;
            ended[j].first = each[i].first[j];
            strcpy(ended[j].server, "develop.roblox.com");
        }
        CHECK(lostAfter(place, each[i].after) == each[i].lost);
    }
    // Somebody else's server may take as long as it wants.
    int other, elses = greeted("example.com", &other);
    allowed = 10;
    CHECK(!lostAfter(elses, 600));
    int fds[] = {fd, alive, idle, files, place, elses, other};
    for (int i = 0; i < 7; i++) close(fds[i]);
    for (int i = 0; i < 6; i++) close(others[i]);
}

static void withoutTlsTheFirstLineSaysWhatItDoes(void) {
    static const char ask[] = "GET / HTTP/1.1\r\n\r\n", change[] = "POST / HTTP/1.1\r\n\r\n";
    int other, fd = begun(ask, sizeof ask - 1, &other);
    CHECK(!of(fd) && option(fd, IPPROTO_TCP, TCP_KEEPCNT) == 5);
    CHECK(local_send(fd, change, sizeof change - 1, 0) > 0 && option(fd, IPPROTO_TCP, TCP_KEEPCNT) == 25);
    close(fd);
    close(other);
}

int main(void) {
    polls = true;
    at = (struct sockaddr_in){.sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    door = socket(AF_INET, SOCK_STREAM, 0);
    CHECK(!bind(door, (struct sockaddr *)&at, sizeof at) && !listen(door, 9));
    CHECK(!getsockname(door, (struct sockaddr *)&at, &(socklen_t){sizeof at}));
    filesComeAgainOnceCurlWaited();
    memset(ended, 0, sizeof ended);
    aProxyThatDoesNotAnswerIsAskedAgain();
    othersComeAgainOnlyWhereThatDoesNoHarm();
    withoutTlsTheFirstLineSaysWhatItDoes();
}
