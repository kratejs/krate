#include <stdio.h>
#define SQUARE(x) ((x) * (x))

/* A tiny program. */
static int add(int a, int b) { return a + b; }

int main(int argc, char **argv) {
    const char *name = argc > 1 ? argv[1] : "world";
    printf("hello, %s %d\n", name, SQUARE(add(2, 3)));
    for (int i = 0; i < 3; i++) {
        if (i % 2 == 0) continue; // skip even
    }
    return 0;
}
