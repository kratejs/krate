/* A sampling profiler for one process that needs no rights: LD_PRELOAD this
 * library and set KRATE_SAMPLES to the file for the stacks. Every millisecond of
 * processor time the kernel interrupts a thread that uses it, and the handler
 * keeps the return addresses of its stack. SIGUSR1 starts and SIGUSR2 stops the
 * sampling; samples.py makes a table of the file.
 *
 * With -DQUICKJS='"<rquickjs-sys>/quickjs/quickjs.c"' it knows the structures of
 * the script engine and also keeps the functions of the scripts that run.
 *
 * File: lines of "tid milliseconds address address ... | function file:line ...", then the
 * maps of the process. The innermost frame comes first in both parts. The time is
 * that of the system's clock.
 */
#ifdef QUICKJS
#include QUICKJS
#else
#define _GNU_SOURCE
#endif
#include <execinfo.h>
#include <pthread.h>
#include <semaphore.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/syscall.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>

enum { DEPTH = 96, SAMPLES = 60000, CALLS = 24 };
struct call { char name[28], file[28]; int line; };
struct sample { double at_ms; int tid, depth, calls; void *at[DEPTH]; struct call call[CALLS]; };
static struct sample *samples;
static atomic_int used;

#ifdef QUICKJS
static JSRuntime *volatile runtime;
static volatile int script_thread;

/* The shell calls it for every page that starts scripts. */
__attribute__((visibility("default"))) void krate_sampler_context(JSContext *ctx) {
    runtime = ctx ? ctx->rt : NULL;
    script_thread = (int)syscall(SYS_gettid);
}

/* The end of a text of 8 bits, which has the part of a path that matters. */
static void text(char out[28], JSAtom atom) {
    out[0] = 0;
    if (__JS_AtomIsTaggedInt(atom) || atom >= (JSAtom)runtime->atom_size) return;
    JSString *s = runtime->atom_array[atom];
    if (s->is_wide_char) return;
    int len = s->len, from = len > 27 ? len - 27 : 0;
    memcpy(out, str8(s) + from, len - from);
    out[len - from] = 0;
    for (char *c = out; *c; c++) if (*c == ' ' || *c == '\n') *c = '_';
}

static void calls(struct sample *s) {
    s->calls = 0;
    if (!runtime || s->tid != script_thread) return;
    int left = 200;
    for (JSStackFrame *f = runtime->current_stack_frame; f && left-- && s->calls < CALLS; f = f->prev_frame) {
        if (JS_VALUE_GET_TAG(f->cur_func) != JS_TAG_OBJECT) continue;
        JSObject *o = JS_VALUE_GET_OBJ(f->cur_func);
        if (o->class_id != JS_CLASS_BYTECODE_FUNCTION) continue;
        JSFunctionBytecode *b = o->u.func.function_bytecode;
        struct call *c = &s->call[s->calls++];
        text(c->name, b->func_name);
        text(c->file, b->filename);
        c->line = b->line_num;
    }
}
#else
static void calls(struct sample *s) { s->calls = 0; }
#endif

static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_REALTIME, &t);
    return t.tv_sec * 1000.0 + t.tv_nsec / 1e6;
}

static void tick(int sig) {
    (void)sig;
    int n = atomic_fetch_add(&used, 1);
    if (n >= SAMPLES) return;
    samples[n].at_ms = now();
    samples[n].tid = (int)syscall(SYS_gettid);
    samples[n].depth = backtrace(samples[n].at, DEPTH);
    calls(&samples[n]);
}

static void every(int us) {
    struct itimerval t = {{0, us}, {0, us}};
    setitimer(ITIMER_PROF, &t, NULL);
}

static void start(int sig) { (void)sig; atomic_store(&used, 0); every(1000); }

static sem_t ended;
static void stop(int sig) { (void)sig; every(0); sem_post(&ended); }

/* Waits on a thread of its own: a handler may not write files. */
static void *writer(void *none) {
    sigset_t all;
    sigfillset(&all);
    pthread_sigmask(SIG_BLOCK, &all, NULL);
    while (sem_wait(&ended)) {}
    FILE *out = fopen(getenv("KRATE_SAMPLES"), "w");
    if (!out) return none;
    int n = atomic_load(&used);
    for (int i = 0; i < n && i < SAMPLES; i++) {
        fprintf(out, "%d %.1f", samples[i].tid, samples[i].at_ms);
        for (int d = 0; d < samples[i].depth; d++) fprintf(out, " %p", samples[i].at[d]);
        fputs(" |", out);
        for (int c = 0; c < samples[i].calls; c++) {
            struct call *call = &samples[i].call[c];
            fprintf(out, " %s %s:%d", call->name[0] ? call->name : "-", call->file, call->line);
        }
        fputc('\n', out);
    }
    fputs("maps\n", out);
    FILE *maps = fopen("/proc/self/maps", "r");
    char line[1024];
    while (maps && fgets(line, sizeof line, maps)) fputs(line, out);
    if (maps) fclose(maps);
    fputs("end\n", out);
    fclose(out);
    return none;
}

__attribute__((constructor)) static void begin(void) {
    if (!getenv("KRATE_SAMPLES")) return;
    unsetenv("LD_PRELOAD");
    void *warm[4];
    backtrace(warm, 4);
    samples = mmap(NULL, sizeof(struct sample) * SAMPLES, PROT_READ | PROT_WRITE,
                   MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
    pthread_t thread;
    sem_init(&ended, 0, 0);
    pthread_create(&thread, NULL, writer, NULL);
    struct sigaction a = {.sa_flags = SA_RESTART};
    a.sa_handler = tick;
    sigaction(SIGPROF, &a, NULL);
    a.sa_handler = start;
    sigaction(SIGUSR1, &a, NULL);
    a.sa_handler = stop;
    sigaction(SIGUSR2, &a, NULL);
    if (getenv("KRATE_SAMPLE_START")) start(0);
}
