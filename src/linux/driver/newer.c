/* What the C library got after 2.31, for the libraries inside the driver that were built with a newer one. No header: those would lead back here. */
typedef unsigned long size_t; typedef __builtin_va_list va_list;
long strtol(const char *, char **, int); unsigned long strtoul(const char *, char **, int); long long strtoll(const char *, char **, int); unsigned long long strtoull(const char *, char **, int);
int vsscanf(const char *, const char *, va_list); int vfscanf(void *, const char *, va_list); long getrandom(void *, size_t, unsigned);

long __isoc23_strtol(const char *s, char **e, int b) { return strtol(s, e, b); }
unsigned long __isoc23_strtoul(const char *s, char **e, int b) { return strtoul(s, e, b); }
long long __isoc23_strtoll(const char *s, char **e, int b) { return strtoll(s, e, b); }
unsigned long long __isoc23_strtoull(const char *s, char **e, int b) { return strtoull(s, e, b); }
int __isoc23_sscanf(const char *s, const char *f, ...) { va_list a; __builtin_va_start(a, f); int n = vsscanf(s, f, a); __builtin_va_end(a); return n; }
int __isoc23_fscanf(void *s, const char *f, ...) { va_list a; __builtin_va_start(a, f); int n = vfscanf(s, f, a); __builtin_va_end(a); return n; }
unsigned arc4random(void) { unsigned n = 0; getrandom(&n, sizeof n, 0); return n; }
struct { size_t n[10]; } mallinfo2(void) { return (__typeof__(mallinfo2())){{0}}; }  /* only LLVM's statistics */
char __libc_single_threaded;  /* never sure of it */
