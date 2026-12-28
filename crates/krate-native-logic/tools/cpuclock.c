/* Makes the monotonic clock of a program the processor time of its thread
 * plus the time it slept, so that other programs on the machine do not show in
 * what it measures. LD_PRELOAD. */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <time.h>
#include <sys/syscall.h>
#include <unistd.h>
static __thread long long slept;
int clock_gettime(clockid_t c, struct timespec *t) {
    if (c != CLOCK_MONOTONIC) return syscall(SYS_clock_gettime, c, t);
    syscall(SYS_clock_gettime, CLOCK_THREAD_CPUTIME_ID, t);
    long long n = t->tv_sec * 1000000000LL + t->tv_nsec + slept + 1000000000000LL;
    t->tv_sec = n / 1000000000LL; t->tv_nsec = n % 1000000000LL;
    return 0;
}
static void add(const struct timespec *t) { slept += t->tv_sec * 1000000000LL + t->tv_nsec; }
int nanosleep(const struct timespec *t, struct timespec *r) { add(t); return syscall(SYS_nanosleep, t, r); }
int clock_nanosleep(clockid_t c, int f, const struct timespec *t, struct timespec *r) {
    if (!f) { add(t); return syscall(SYS_nanosleep, t, r) ? 4 : 0; }
    return syscall(SYS_clock_nanosleep, c, f, t, r);
}
