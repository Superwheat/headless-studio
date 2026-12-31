// gcc -shared -fPIC -O2 -o full.so full.c -ldl : a disk that is full while the file FULL_WHEN exists, for everything below FULL_DIR.
// LD_PRELOAD it into the starter. The download is not reached: linux/launcher needs no C library of the system.
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/statvfs.h>
#include <sys/uio.h>
#include <unistd.h>

static int full(int fd) {
    char link[32], path[4096]; const char *dir = getenv("FULL_DIR"), *when = getenv("FULL_WHEN"); int was = errno;
    if (!dir || !when || access(when, F_OK)) { errno = was; return 0; }
    snprintf(link, sizeof link, "/proc/self/fd/%d", fd);
    ssize_t n = readlink(link, path, sizeof path - 1); errno = was;
    return n > 0 && (path[n] = 0, !strncmp(path, dir, strlen(dir)));
}
#define NEXT(name) ((__typeof__(&name))dlsym(RTLD_NEXT, #name))
#define FULL(name, result, args, call) result name args { if (full(fd)) { errno = ENOSPC; return -1; } return NEXT(name) call; }
FULL(write, ssize_t, (int fd, const void *p, size_t n), (fd, p, n))
FULL(writev, ssize_t, (int fd, const struct iovec *v, int n), (fd, v, n))
FULL(pwrite, ssize_t, (int fd, const void *p, size_t n, off_t at), (fd, p, n, at))
FULL(pwrite64, ssize_t, (int fd, const void *p, size_t n, off64_t at), (fd, p, n, at))
FULL(pwritev, ssize_t, (int fd, const struct iovec *v, int n, off_t at), (fd, v, n, at))
FULL(copy_file_range, ssize_t, (int from, off64_t *a, int fd, off64_t *b, size_t n, unsigned f), (from, a, fd, b, n, f))
static int none(const char *path, struct statvfs *s) {
    const char *dir = getenv("FULL_DIR"), *when = getenv("FULL_WHEN");
    if (dir && when && !access(when, F_OK) && !strncmp(path, dir, strlen(dir))) s->f_bavail = s->f_bfree = 0;
    return 0;
}
int statvfs(const char *path, struct statvfs *s) { int r = NEXT(statvfs)(path, s); return r ? r : none(path, s); }
int statvfs64(const char *path, struct statvfs64 *s) { int r = NEXT(statvfs64)(path, s); return r ? r : none(path, (struct statvfs *)s); }
