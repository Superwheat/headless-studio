// What curl's connections do on a bad line: studio.m puts these in the place of the system's own.
// Nothing here is Studio's, see tests/sockets.c.
#pragma once
#include <errno.h>
#include <fcntl.h>
#include <mach/clock_types.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <poll.h>
#include <stdbool.h>
#include <stdlib.h>
#include <string.h>
#include <sys/param.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

static bool ends(const char *name, const char *with) {
    size_t n = strlen(name), m = strlen(with);
    return n > m && !strcasecmp(name + n - m, with);
}

// Some new connections to Roblox stand, but nothing they say is answered, a third of them on a
// crowded line. Studio waits a minute for each, and for one at its start with the place still
// closed. On a quiet line the TLS greeting came back within 300 ms. After 350 ms try another
// connection alongside the first, then wait one second, two and so on. The first reply wins.
// Only the greeting is repeated. Studio asks and waits on the same thread.
struct Hello {
    struct Hello *next;
    int fd, beside, tries;
    in_port_t port; // by which fd is still the same connection
    bool said;
    uint64_t due;
    nfds_t at, extra;
    socklen_t length;
    struct sockaddr_storage to;
    size_t size;
    char text[];
};
static _Thread_local struct Hello *hellos;
static _Thread_local bool polls;

// A connection can also fall silent later, where a proxy or a VPN confirms everything by itself, with
// up to 64 files asked for on it. Studio waits two minutes for them and then asks again on the same
// one. End it once curl has waited for five seconds and nothing came: what has no answer yet goes out
// again on a new one. The same after ten seconds for what else is asked of Roblox, if a second time
// does no harm, and for a proxy that is asked for a way to any server. See delivery.rs.
struct Quiet {
    struct Quiet *next;
    int fd, limit, first; // seconds, see patience
    in_port_t port;       // as above
    char server[64];
    bool files, way;  // a proxy was asked for the way there
    bool used, waits; // curl waits there, since when nothing came or much went out
    uint64_t since, through;
    nfds_t at;
};
static _Thread_local struct Quiet *quiets;
// The last ones that were ended, and how many seconds the first of that kind has.
static _Thread_local struct { uint64_t at; int first; char server[64]; } ended[16];
#ifdef RENIUM_LAZY_VIEW
extern int silenceFor(const char *, uint64_t *);
#else
static int silenceFor(const char *server, uint64_t *uploaded) { return -1; }
#endif

static in_port_t ownPort(int fd) {
    struct sockaddr_storage own;
    return getsockname(fd, (struct sockaddr *)&own, &(socklen_t){sizeof own}) ? 0 : ((struct sockaddr_in *)&own)->sin_port;
}
static bool unanswered(int fd, in_port_t port) {
    struct tcp_connection_info info;
    return port && ownPort(fd) == port &&
           !getsockopt(fd, IPPROTO_TCP, TCP_CONNECTION_INFO, &info, &(socklen_t){sizeof info}) && !info.tcpi_rxbytes;
}
// When a VPN goes on or a router starts again, the other end of a connection is gone and nobody says
// so. macOS then repeats what it sent for minutes, and one that only waits for an answer waits for
// good. `limit` seconds without a word from there are enough: what has no answer goes out again on a
// new connection.
static void noticeLoss(int fd, int limit) {
    const int options[][3] = {{SOL_SOCKET, SO_KEEPALIVE, 1}, {IPPROTO_TCP, TCP_KEEPALIVE, 5}, {IPPROTO_TCP, TCP_KEEPINTVL, 1},
                              {IPPROTO_TCP, TCP_KEEPCNT, limit - 5}, {IPPROTO_TCP, TCP_RXT_CONNDROPTIME, limit}};
    for (int i = 0; i < 5; i++) setsockopt(fd, options[i][0], options[i][1], &options[i][2], sizeof(int));
}
// The sign-in's own connections stay as they are.
static bool signsIn(const void *greeting, size_t size) {
    return memmem(greeting, size, "auth.roblox.com", 15) || memmem(greeting, size, "www.roblox.com", 14);
}
// macOS asks for a connection for 75 s, at last only every 32. A new attempt finds out sooner that
// the line is back.
static int local_connect(int fd, const struct sockaddr *to, socklen_t size) {
    setsockopt(fd, IPPROTO_TCP, TCP_CONNECTIONTIMEOUT, &(int){10}, sizeof(int));
    return connect(fd, to, size);
}
REPLACE(connect);

static void leaveBeside(struct Hello *hello) {
    if (hello->beside >= 0) close(hello->beside);
    hello->beside = -1;
}
static void askBeside(struct Hello *hello) {
    leaveBeside(hello);
    hello->said = false;
    int fd = hello->beside = socket(hello->to.ss_family, SOCK_STREAM, 0);
    if (fd < 0) return;
    const int options[][2] = {{SOL_SOCKET, SO_NOSIGPIPE}, {SOL_SOCKET, SO_KEEPALIVE}, {IPPROTO_TCP, TCP_NODELAY}};
    for (int i = 0; i < 3; i++) {
        int value;
        socklen_t size = sizeof value;
        if (!getsockopt(hello->fd, options[i][0], options[i][1], &value, &size)) setsockopt(fd, options[i][0], options[i][1], &value, size);
    }
    if (!signsIn(hello->text, hello->size)) noticeLoss(fd, 10);
    fcntl(fd, F_SETFD, FD_CLOEXEC);
    fcntl(fd, F_SETFL, O_NONBLOCK);
    if (connect(fd, (struct sockaddr *)&hello->to, hello->length) && errno != EINPROGRESS) leaveBeside(hello);
}
static int pollBeside(struct pollfd *fds, nfds_t count, int ms) {
    nfds_t all = count;
    for (struct Hello *hello = hellos; hello; hello = hello->next) all++;
    struct pollfd every[all];
    memcpy(every, fds, count * sizeof *fds);
    all = count;
    uint64_t now = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    for (struct Hello **from = &hellos, *hello; (hello = *from);) {
        if (!unanswered(hello->fd, hello->port)) {
            leaveBeside(hello);
            *from = hello->next;
            free(hello);
            continue;
        }
        from = &hello->next;
        hello->extra = 0;
        for (hello->at = 0; hello->at < count && fds[hello->at].fd != hello->fd;) hello->at++;
        if (hello->at == count) continue;
        if (now >= hello->due) {
            askBeside(hello);
            hello->due = now + ++hello->tries * NSEC_PER_SEC;
        }
        int left = (int)((hello->due - now) / NSEC_PER_MSEC) + 1;
        if (ms < 0 || ms > left) ms = left;
        if (hello->beside < 0) continue;
        every[hello->extra = all++] = (struct pollfd){hello->beside, hello->said ? POLLIN : POLLOUT, 0};
    }
    int ready = poll(every, all, ms), error = errno;
    for (nfds_t i = 0; i < count; i++) fds[i].revents = ready > 0 ? every[i].revents : 0;
    for (struct Hello *hello = ready > 0 ? hellos : NULL; hello; hello = hello->next) {
        if (!hello->extra || !every[hello->extra].revents) continue;
        ready--;
        if (every[hello->at].revents) continue;
        char first;
        if (!hello->said) {
            hello->said = send(hello->beside, hello->text, hello->size, 0) == (ssize_t)hello->size;
            if (!hello->said) leaveBeside(hello);
        } else if (recv(hello->beside, &first, 1, MSG_PEEK) == 1 && unanswered(hello->fd, hello->port) &&
                   dup2(hello->beside, hello->fd) >= 0) {
            fcntl(hello->fd, F_SETFD, FD_CLOEXEC);
            for (struct Quiet *quiet = quiets; quiet; quiet = quiet->next) if (quiet->fd == hello->fd) quiet->port = ownPort(quiet->fd);
            fds[hello->at].revents = POLLIN;
            ready++;
        } else leaveBeside(hello);
    }
    errno = error;
    return ready;
}
static void watch(int fd, const char *server, bool way) {
    for (struct Quiet **from = &quiets, *quiet; (quiet = *from);) {
        if (quiet->fd != fd && ownPort(quiet->fd) == quiet->port) {
            from = &quiet->next;
            continue;
        }
        *from = quiet->next;
        free(quiet);
    }
    struct Quiet *quiet = malloc(sizeof *quiet);
    *quiet = (struct Quiet){.next = quiets, .fd = fd, .limit = 10, .port = ownPort(fd), .way = way, .used = true};
    strlcpy(quiet->server, server, sizeof quiet->server);
    // Asking any of these twice does no harm.
    quiet->files = ends(server, ".rbxcdn.com") || !strcasecmp(server, "contentdelivery.roblox.com") ||
                   !strcasecmp(server, "assetdelivery.roblox.com") || !strcasecmp(server, "thumbnails.roblox.com");
    quiets = quiet;
}
// For how many seconds curl waits there, or 0 while that has no end.
static int patience(struct Quiet *quiet, uint64_t now) {
    uint64_t sent = 0;
    int first = quiet->first = quiet->way ? 10 : quiet->files ? 5 : silenceFor(quiet->server, &sent);
    // Roblox says nothing until the whole place arrives. Count progress
    // even after curl has put the last piece in the socket's send buffer.
    if (sent) {
        int pending = 0;
        getsockopt(quiet->fd, SOL_SOCKET, SO_NWRITE, &pending, &(socklen_t){sizeof pending});
        sent -= MIN(sent, (uint64_t)pending);
        if (sent > quiet->through) quiet->since = now;
    }
    quiet->through = sent;
    // The line may come back in time for what must not go out twice.
    int limit = first ? 10 : 30;
    if (limit != quiet->limit) noticeLoss(quiet->fd, quiet->limit = limit);
    if (first <= 0 || !(quiet->way || quiet->files || ends(quiet->server, ".roblox.com"))) return 0;
    // A server that is slow for everybody gets twice as long after the second and each later one, for
    // a minute. After the first the line may only have been away for longer.
    int before = 0;
    for (int i = 0; i < 16; i++) {
        before += ended[i].at && ended[i].at <= quiet->since && now - ended[i].at < 60 * NSEC_PER_SEC && ended[i].first >= first &&
                  !strcasecmp(ended[i].server, quiet->server);
    }
    return first << MIN(MAX(before - 1, 0), 4);
}
static void giveUp(const struct Quiet *lost, uint64_t now) {
    static _Thread_local unsigned next;
    struct Quiet one = *lost;
    ended[next].at = now;
    ended[next].first = one.first;
    strlcpy(ended[next].server, one.server, sizeof one.server);
    next = (next + 1) % 16;
    // curl would try its idle ones next, which are as silent if the line was cut, those to other
    // servers, too. A new one takes a tenth of a second.
    for (struct Quiet **from = &quiets, *quiet; (quiet = *from);) {
        bool same = quiet->waits && quiet->way == one.way && quiet->since <= one.since && !strcasecmp(quiet->server, one.server);
        if (quiet->used && (!same || (!quiet->way && unanswered(quiet->fd, quiet->port)))) {
            from = &quiet->next;
            continue;
        }
        if (ownPort(quiet->fd) == quiet->port) shutdown(quiet->fd, SHUT_RD);
        *from = quiet->next;
        free(quiet);
    }
}
static int pollQuiet(struct pollfd *fds, nfds_t count, int ms) {
    uint64_t now = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    struct Quiet *lost = NULL;
    int most = ms;
    for (struct Quiet *quiet = quiets; quiet; quiet = quiet->next) {
        bool used = false;
        quiet->at = count;
        for (nfds_t i = 0; i < count && quiet->at == count; i++) {
            if (fds[i].fd != quiet->fd) continue;
            used = true;
            if (fds[i].events & POLLIN) quiet->at = i;
        }
        if (!ms && quiet->at == count) continue; // curl only looks after another one
        if (!quiet->waits) quiet->since = now;
        quiet->used = used;
        quiet->waits = quiet->at < count;
        if (!quiet->waits) continue;
        uint64_t due = quiet->since + 5 * NSEC_PER_SEC;
        if (now >= due) {
            if (ownPort(quiet->fd) != quiet->port) continue;
            int seconds = patience(quiet, now);
            if (!seconds) continue;
            due = quiet->since + seconds * NSEC_PER_SEC;
            if (now >= due) {
                // pollBeside looks after a greeting without an answer.
                char byte;
                bool answered = quiet->way || !unanswered(quiet->fd, quiet->port);
                if (!lost && ms && answered && recv(quiet->fd, &byte, 1, MSG_PEEK | MSG_DONTWAIT) < 0) lost = quiet;
                continue;
            }
        }
        int left = (int)((due - now) / NSEC_PER_MSEC) + 1;
        if (most < 0 || most > left) most = left;
    }
    if (lost) giveUp(lost, now);
    // After Solo, curl checks each connecting socket separately on every pass.
    // A zero-time poll can still wake the Mac. Use select to rule out work,
    // leaving poll to report the exact flags on readiness or error.
    if (!most && !hellos && count == 1 && fds->events == (POLLOUT | POLLPRI) && (unsigned)fds->fd < FD_SETSIZE) {
        fd_set read, write, except;
        FD_ZERO(&read);
        FD_SET(fds->fd, &read);
        write = except = read;
        if (select(fds->fd + 1, &read, &write, &except, &(struct timeval){0}) == 0) {
            fds->revents = 0;
            return 0;
        }
    }
    int ready = (hellos ? pollBeside : poll)(fds, count, most), error = errno;
    now = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    for (struct Quiet *quiet = ready > 0 ? quiets : NULL; quiet; quiet = quiet->next) {
        if (quiet->at < count && fds[quiet->at].revents & ~POLLOUT) quiet->since = now;
    }
    errno = error;
    return ready;
}
// The server that a TLS greeting names, or that a proxy is asked for a way to, with CONNECT or in SOCKS.
static bool serverOf(const unsigned char *text, size_t size, char server[64]) {
    size_t at = 0, length = 0;
    if (text[0] == 'C') {
        const char *end = memchr(text, ':', size);
        at = 8;
        length = end ? end - (const char *)text - at : 0;
    } else if (text[0] == 5) {
        at = 5;
        length = text[4];
    } else for (size_t i = 0; i + 9 < size && !length; i++) {
        const unsigned char *name = text + i; // the extension has its number, its length, that of a list, a kind and the length of a name
        if (name[0] || name[1] || name[2] || name[4] || name[6] || name[7] || name[3] != name[8] + 5 || name[5] != name[8] + 3) continue;
        at = i + 9;
        length = name[8];
    }
    if (!length || length > 63 || at + length > size) return false;
    memcpy(server, text + at, length);
    server[length] = 0;
    return true;
}
static ssize_t local_send(int fd, const void *data, size_t size, int flags) {
    ssize_t sent = send(fd, data, size, flags);
    const unsigned char *text = data;
    // Over HTTP/1.1 nothing comes back until a whole place has gone out. That goes in pieces as large as
    // TLS allows, and a question or what Studio reports meanwhile in smaller ones.
    for (struct Quiet *quiet = sent > 0 && size > 16000 ? quiets : NULL; quiet; quiet = quiet->next) {
        if (quiet->fd == fd) quiet->since = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    }
    if (!polls || sent != (ssize_t)size || size < 9) return sent;
    // TLS's ClientHello, with the name of the server in it.
    bool greets = text[0] == 22 && text[1] == 3 && text[5] == 1;
    bool way = !memcmp(text, "CONNECT ", 8) || (text[0] == 5 && text[1] == 1 && text[3] == 3);
    if (!greets && !way) {
        // Without TLS the first line says what it does.
        if (text[0] >= 'A' && text[0] <= 'Z') noticeLoss(fd, memcmp(text, "GET ", 4) ? 30 : 10);
        return sent;
    }
    char server[64];
    if (!signsIn(data, size)) {
        noticeLoss(fd, 10);
        // Studio waits for news from this one.
        if (serverOf(text, size, server) && strcasecmp(server, "realtime-signalr.roblox.com")) watch(fd, server, way);
    }
    if (way || (!memmem(data, size, "roblox.com", 10) && !memmem(data, size, "rbxcdn.com", 10))) return sent;
    struct Hello *hello = malloc(sizeof *hello + size);
    *hello = (struct Hello){.next = hellos, .fd = fd, .beside = -1, .port = ownPort(fd), .size = size, .length = sizeof hello->to,
                            .due = clock_gettime_nsec_np(CLOCK_UPTIME_RAW) + 350 * NSEC_PER_MSEC};
    memcpy(hello->text, data, size);
    // The second hello of a connection belongs to its first answer, and one through a proxy to that.
    if (unanswered(fd, hello->port) && !getpeername(fd, (struct sockaddr *)&hello->to, &hello->length)) hellos = hello;
    else free(hello);
    return sent;
}
REPLACE(send);
