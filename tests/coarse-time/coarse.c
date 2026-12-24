// A disk whose file times move in coarse steps, for tests: every time a program asks about a file, the change and
// modification times it gets back are rounded down to a step of LASTCOPY_TEST_STEP_NS nanoseconds.
// Older Linux kernels step by 1 to 10 ms, HFS+ by a second, FAT by two seconds. The files themselves are untouched.
// Build: cc -shared -fPIC -O2 -o coarse.so coarse.c -ldl      Use: LD_PRELOAD=./coarse.so LASTCOPY_TEST_STEP_NS=4000000 prog
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdlib.h>
#include <sys/stat.h>
#include <fcntl.h>

static long long step(void) {
    static long long s = -1;
    if (s < 0) { const char *e = getenv("LASTCOPY_TEST_STEP_NS"); s = e ? atoll(e) : 4000000; if (s < 1) s = 1; }
    return s;
}
static void coarse(long long *sec, long long *nsec) {
    long long t = *sec * 1000000000LL + *nsec, g = step();
    t -= ((t % g) + g) % g;
    *sec = t / 1000000000LL; *nsec = t % 1000000000LL;
}
static void fix_stat(struct stat *st) {
    long long s, n;
    s = st->st_mtim.tv_sec; n = st->st_mtim.tv_nsec; coarse(&s, &n); st->st_mtim.tv_sec = s; st->st_mtim.tv_nsec = n;
    s = st->st_ctim.tv_sec; n = st->st_ctim.tv_nsec; coarse(&s, &n); st->st_ctim.tv_sec = s; st->st_ctim.tv_nsec = n;
}
static void fix_statx(struct statx *st) {
    long long s, n;
    s = st->stx_mtime.tv_sec; n = st->stx_mtime.tv_nsec; coarse(&s, &n); st->stx_mtime.tv_sec = s; st->stx_mtime.tv_nsec = n;
    s = st->stx_ctime.tv_sec; n = st->stx_ctime.tv_nsec; coarse(&s, &n); st->stx_ctime.tv_sec = s; st->stx_ctime.tv_nsec = n;
}
#define NEXT(name) static typeof(name) *next; if (!next) next = dlsym(RTLD_NEXT, #name)

int statx(int fd, const char *restrict path, int flags, unsigned mask, struct statx *restrict st) {
    NEXT(statx); int r = next(fd, path, flags, mask, st); if (r == 0) fix_statx(st); return r;
}
int fstatat(int fd, const char *restrict path, struct stat *restrict st, int flags) {
    NEXT(fstatat); int r = next(fd, path, st, flags); if (r == 0) fix_stat(st); return r;
}
int fstat(int fd, struct stat *st) { NEXT(fstat); int r = next(fd, st); if (r == 0) fix_stat(st); return r; }
int stat(const char *restrict path, struct stat *restrict st) { NEXT(stat); int r = next(path, st); if (r == 0) fix_stat(st); return r; }
int lstat(const char *restrict path, struct stat *restrict st) { NEXT(lstat); int r = next(path, st); if (r == 0) fix_stat(st); return r; }
#ifdef __GLIBC__
int fstatat64(int fd, const char *restrict path, struct stat64 *restrict st, int flags) {
    NEXT(fstatat64); int r = next(fd, path, st, flags); if (r == 0) fix_stat((struct stat *)st); return r;
}
int fstat64(int fd, struct stat64 *st) { NEXT(fstat64); int r = next(fd, st); if (r == 0) fix_stat((struct stat *)st); return r; }
int stat64(const char *restrict path, struct stat64 *restrict st) { NEXT(stat64); int r = next(path, st); if (r == 0) fix_stat((struct stat *)st); return r; }
int lstat64(const char *restrict path, struct stat64 *restrict st) { NEXT(lstat64); int r = next(path, st); if (r == 0) fix_stat((struct stat *)st); return r; }
#endif
