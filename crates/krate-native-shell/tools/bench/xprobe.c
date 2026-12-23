/* xprobe <window>: input as a user makes it and the time until it shows, for
 * any program on an X11 display. Input goes through XTest. XDamage tells when
 * the program drew into its window, and the pixels of the region that is
 * watched tell whether that drawing shows the answer.
 *
 * Commands on stdin, one line of answer for each. Times are milliseconds.
 *   roi X Y W H         the region that is watched, in the window
 *   move X Y            the pointer, in the window
 *   click               button 1; from the release to the changed region
 *   down, up            the button alone
 *   key CODE [MASKCODE] a key, from its press to the changed region
 *   burst CODE N MS     N keys with MS between them, no waiting for pictures
 *   record MS           the times at which pictures came, for MS
 *   wheel MS EVERY      the same while the wheel turns down once in EVERY ms
 *   first MS            the time until the window has two colours in the region
 *
 * The declarations are those of Xlib, whose headers this machine may lack.
 */
#define _GNU_SOURCE
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

typedef struct _XDisplay Display;
typedef unsigned long XID;
typedef struct {
    int width, height, xoffset, format;
    char *data;
    int byte_order, bitmap_unit, bitmap_bit_order, bitmap_pad, depth, bytes_per_line, bits_per_pixel;
} XImage;
typedef union { int type; long pad[24]; } XEvent;
Display *XOpenDisplay(const char *);
int XConnectionNumber(Display *);
int XPending(Display *);
int XNextEvent(Display *, XEvent *);
int XFlush(Display *);
int XSync(Display *, int);
XImage *XGetImage(Display *, XID, int, int, unsigned, unsigned, unsigned long, int);
int XDestroyImage(XImage *);
int XTranslateCoordinates(Display *, XID, XID, int, int, int *, int *, XID *);
XID XDefaultRootWindow(Display *);
typedef int (*Handler)(Display *, void *);
Handler XSetErrorHandler(Handler);
int XDamageQueryExtension(Display *, int *, int *);
XID XDamageCreate(Display *, XID, int);
int XTestFakeKeyEvent(Display *, unsigned, int, unsigned long);
int XTestFakeButtonEvent(Display *, unsigned, int, unsigned long);
int XTestFakeMotionEvent(Display *, int, int, int, unsigned long);

enum { Z_PIXMAP = 2, RAW_RECTANGLES = 0, MAX_TIMES = 200000 };
static Display *dpy;
static XID win;
static int damage_event;
static int roi[4] = {0, 0, 64, 64};
static char *before;
static size_t before_len;
static double times[MAX_TIMES];

static int ignore(Display *d, void *e) { (void)d; (void)e; return 0; }

static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_REALTIME, &t);
    return t.tv_sec * 1000.0 + t.tv_nsec / 1e6;
}

/* Waits for a picture until `end`. Returns when it came, or 0. */
static double picture(double end) {
    for (;;) {
        while (XPending(dpy)) {
            XEvent e;
            XNextEvent(dpy, &e);
            if (e.type == damage_event) return now();
        }
        double left = end - now();
        if (left <= 0) return 0;
        struct pollfd p = {XConnectionNumber(dpy), POLLIN, 0};
        struct timespec t = {(time_t)(left / 1000), (long)((left - 1000 * (long)(left / 1000)) * 1e6)};
        ppoll(&p, 1, &t, NULL);
    }
}

static char *look(size_t *len) {
    XImage *i = XGetImage(dpy, win, roi[0], roi[1], roi[2], roi[3], ~0ul, Z_PIXMAP);
    if (!i) return NULL;
    *len = (size_t)i->bytes_per_line * i->height;
    char *copy = malloc(*len);
    memcpy(copy, i->data, *len);
    XDestroyImage(i);
    return copy;
}

static void remember(void) {
    free(before);
    before = look(&before_len);
    XSync(dpy, 0);
    while (XPending(dpy)) { XEvent e; XNextEvent(dpy, &e); }
}

static int changed(void) {
    size_t len;
    char *is = look(&len);
    int c = is && before && (len != before_len || memcmp(is, before, len));
    free(is);
    return c;
}

/* The answer to an input sent at `sent`: when the region changed. */
static void answer(double sent) {
    double end = sent + 5000, at;
    int pictures = 0;
    while ((at = picture(end))) {
        pictures++;
        if (changed()) {
            printf("ok %.3f %d %.3f\n", at - sent, pictures, sent);
            return;
        }
    }
    printf("error the region did not change (%d pictures)\n", pictures);
}

static void record(double ms, double every) {
    XSync(dpy, 0);
    while (XPending(dpy)) { XEvent e; XNextEvent(dpy, &e); }
    double start = now(), end = start + ms, next = start;
    int n = 0;
    while (now() < end) {
        double until = end;
        if (every > 0) {
            if (now() >= next) {
                XTestFakeButtonEvent(dpy, 5, 1, 0);
                XTestFakeButtonEvent(dpy, 5, 0, 0);
                XFlush(dpy);
                next += every;
            }
            if (next < until) until = next;
        }
        double at = picture(until);
        if (at && n < MAX_TIMES) times[n++] = at;
    }
    printf("ok");
    for (int i = 0; i < n; i++) printf(" %.2f", times[i] - start);
    printf("\n");
}

static int two_colours(void) {
    XImage *i = XGetImage(dpy, win, roi[0], roi[1], roi[2], roi[3], ~0ul, Z_PIXMAP);
    if (!i) return 0;
    int found = 0;
    unsigned first = *(unsigned *)i->data & 0xffffff;
    for (int y = 0; y < i->height && !found; y++) {
        unsigned *row = (unsigned *)(i->data + (size_t)y * i->bytes_per_line);
        for (int x = 0; x < i->width; x++)
            if ((row[x] & 0xffffff) != first) { found = 1; break; }
    }
    XDestroyImage(i);
    return found;
}

int main(int argc, char **argv) {
    char line[256];
    int error;
    if (argc != 2 || !(dpy = XOpenDisplay(NULL))) return 2;
    XSetErrorHandler(ignore);
    win = strtoul(argv[1], NULL, 0);
    if (!XDamageQueryExtension(dpy, &damage_event, &error)) return 3;
    XDamageCreate(dpy, win, RAW_RECTANGLES);
    XSync(dpy, 0);
    setvbuf(stdout, NULL, _IOLBF, 0);
    puts("ready");
    while (fgets(line, sizeof line, stdin)) {
        double a = 0, b = 0, c = 0, d = 0;
        char name[32] = "";
        int n = sscanf(line, "%31s %lf %lf %lf %lf", name, &a, &b, &c, &d);
        if (n < 1) continue;
        if (!strcmp(name, "roi")) {
            roi[0] = a; roi[1] = b; roi[2] = c; roi[3] = d;
            puts("ok");
        } else if (!strcmp(name, "move")) {
            int x, y;
            XID child;
            XTranslateCoordinates(dpy, win, XDefaultRootWindow(dpy), a, b, &x, &y, &child);
            XTestFakeMotionEvent(dpy, -1, x, y, 0);
            XSync(dpy, 0);
            puts("ok");
        } else if (!strcmp(name, "down") || !strcmp(name, "up")) {
            XTestFakeButtonEvent(dpy, 1, name[0] == 'd', 0);
            XSync(dpy, 0);
            puts("ok");
        } else if (!strcmp(name, "click")) {
            XTestFakeButtonEvent(dpy, 1, 1, 0);
            XSync(dpy, 0);
            /* What the pressed button looks like is not the answer. */
            double quiet = now() + 120;
            while (picture(quiet)) {}
            remember();
            double sent = now();
            XTestFakeButtonEvent(dpy, 1, 0, 0);
            XFlush(dpy);
            answer(sent);
        } else if (!strcmp(name, "key")) {
            remember();
            double sent = now();
            if (b) XTestFakeKeyEvent(dpy, b, 1, 0);
            XTestFakeKeyEvent(dpy, a, 1, 0);
            XTestFakeKeyEvent(dpy, a, 0, 0);
            if (b) XTestFakeKeyEvent(dpy, b, 0, 0);
            XFlush(dpy);
            answer(sent);
        } else if (!strcmp(name, "burst")) {
            double sent = now();
            for (int i = 0; i < b; i++) {
                XTestFakeKeyEvent(dpy, a, 1, 0);
                XTestFakeKeyEvent(dpy, a, 0, 0);
                XFlush(dpy);
                if (c > 0) picture(now() + c);
            }
            printf("ok %.3f\n", sent);
        } else if (!strcmp(name, "record")) {
            record(a, 0);
        } else if (!strcmp(name, "wheel")) {
            record(a, b);
        } else if (!strcmp(name, "first")) {
            double end = now() + a;
            while (!two_colours() && now() < end) picture(now() + 5);
            printf(now() < end ? "ok %.3f\n" : "error nothing was drawn (%.3f)\n", now());
        } else {
            printf("error unknown command %s\n", name);
        }
    }
    return 0;
}
