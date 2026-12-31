/* A game pad for a machine without one: /dev/input/eventN is the file $PADS/eventN, 24 more bytes in it are an event, and what a driver would answer stands in $PADS/eventN.txt:
   "id VENDOR PRODUCT VERSION", "key CODE", "down CODE", "abs CODE VALUE MIN MAX", "ff"; $PADS/eventN.gone is a pulled cable. Linked into a package's
   xinput1_4.so for the live runs, where $PADS is /tmp/pads-$LIVE_RUN: gcc -shared -fPIC -Wl,-Bsymbolic -o xinput1_4.so evdev.o fake.c ntdll.so -ldl */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/stat.h>
#include <unistd.h>
#include <linux/input.h>
static int which[1024];
__attribute__((constructor)) static void run(void) { char b[200]; if (getenv("PADS") || !getenv("LIVE_RUN")) return; snprintf(b, 200, "/tmp/pads-%s", getenv("LIVE_RUN")); setenv("PADS", b, 0); }
static const char *place(const char *p, char *b, const char *end) { if (strncmp(p, "/dev/input", 10) || !getenv("PADS")) return p; snprintf(b, 200, "%s%s%s", getenv("PADS"), p + 10, end); return b; }
int open(const char *p, int fl, ...)
{
    static int (*real)(const char *, int, ...); if (!real) real = dlsym(RTLD_NEXT, "open");
    va_list a; va_start(a, fl); int m = va_arg(a, int); char b[200], g[200]; const char *q = place(p, b, "");
    if (q != p && strstr(p, "event")) { if (!access(place(p, g, ".locked"), F_OK)) { errno = EACCES; return -1; } if (!access(place(p, g, ".readonly"), F_OK) && (fl & 3) != O_RDONLY) { errno = EACCES; return -1; } fl = (fl & ~3) | O_RDWR; }
    int d = real(q, fl, m); if (d >= 0 && d < 1024) which[d] = q != p && strstr(p, "event") ? atoi(p + 16) + 1 : 0; return d;
}
int open64(const char *p, int fl, ...) { va_list a; va_start(a, fl); return open(p, fl, va_arg(a, int)); }
int __xstat(int v, const char *p, struct stat *s) { static int (*real)(int, const char *, struct stat *); if (!real) real = dlsym(RTLD_NEXT, "__xstat"); char b[200]; int r = real(v, place(p, b, ""), s); if (!r && strstr(p, "/dev/input/event")) s->st_rdev = s->st_ino; return r; }
int __xstat64(int v, const char *p, struct stat64 *s) { return __xstat(v, p, (struct stat *)s); }
int stat(const char *p, struct stat *s) { return __xstat(1, p, s); }
static FILE *text(int d, const char *end) { char b[200]; snprintf(b, 200, "%s/event%d%s", getenv("PADS"), which[d] - 1, end); return fopen(b, "r"); }
ssize_t read(int d, void *p, size_t n) { static ssize_t (*real)(int, void *, size_t); if (!real) real = dlsym(RTLD_NEXT, "read"); FILE *f; ssize_t r = real(d, p, n); if (d < 0 || d >= 1024 || !which[d]) return r; if ((f = text(d, ".gone"))) { fclose(f); errno = ENODEV; return -1; } if (!r) { errno = EAGAIN; return -1; } return r; }
ssize_t write(int d, const void *p, size_t n) { static ssize_t (*real)(int, const void *, size_t); if (!real) real = dlsym(RTLD_NEXT, "write"); if (d >= 0 && d < 1024 && which[d]) { const struct input_event *e = p; char b[100]; int k = snprintf(b, 100, "   motor event: type %x effect %d play %d\n", e->type, e->code, e->value); real(2, b, k); return n; } return real(d, p, n); }
int close(int d) { static int (*real)(int); if (!real) real = dlsym(RTLD_NEXT, "close"); if (d >= 0 && d < 1024) which[d] = 0; return real(d); }
int ioctl(int d, unsigned long q, ...)
{
    static int (*real)(int, unsigned long, ...); if (!real) real = dlsym(RTLD_NEXT, "ioctl"); va_list a; va_start(a, q); unsigned char *p = va_arg(a, unsigned char *);
    if (d < 0 || d >= 1024 || !which[d]) return real(d, q, p);
    if (q == EVIOCSFF) { struct ff_effect *e = (void *)p; char b[100]; int k = snprintf(b, 100, "   motors: strong %x weak %x effect %d\n", e->u.rumble.strong_magnitude, e->u.rumble.weak_magnitude, e->id); ((void)!write(2, b, k)); if (e->id == -1) e->id = 3; return 0; }
    FILE *f = text(d, ".txt"); char w[20]; int v[4], nr = _IOC_NR(q), size = _IOC_SIZE(q); char line[100]; if (!f) { errno = ENODEV; return -1; }
    if (nr == 2) memset(p, 0, size); else if (nr >= 0x18 && nr < 0x40) memset(p, 0, size);
    while (fgets(line, 100, f))
    {
        int n = sscanf(line, "%19s %x %i %i %i", w, &v[0], &v[1], &v[2], &v[3]);
        if (n < 1) continue;
        if (nr == 2 && !strcmp(w, "id")) { struct input_id *i = (void *)p; unsigned x, y, z; sscanf(line, "id %x %x %x", &x, &y, &z); i->vendor = x; i->product = y; i->version = z; }
        if ((nr == 0x20 + EV_KEY && !strcmp(w, "key")) || (nr == 0x20 + EV_ABS && !strcmp(w, "abs")) || (nr == 0x18 && !strcmp(w, "down"))) if (v[0] / 8 < size) p[v[0] / 8] |= 1 << v[0] % 8;
        if (nr == 0x20 + EV_FF && !strcmp(w, "ff")) p[FF_RUMBLE / 8] |= 1 << FF_RUMBLE % 8;
        if (nr >= 0x40 && nr < 0x80 && !strcmp(w, "abs") && v[0] == nr - 0x40) { struct input_absinfo *i = (void *)p; memset(i, 0, sizeof *i); i->value = v[1]; i->minimum = v[2]; i->maximum = v[3]; }
    }
    fclose(f); return 0;
}
