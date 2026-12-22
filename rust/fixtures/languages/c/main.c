#include <stdio.h>
#include "point.h"

#define MAX_SIZE 1024
#define MIN(a, b) ((a) < (b) ? (a) : (b))

struct Point {
    int x;
    int y;
};

enum Color {
    RED,
    GREEN = 2,
    BLUE
};

typedef struct Node {
    int value;
    struct Node *next;
} Node;

typedef unsigned long size_t;

static int counter;
extern int compute(int x);

static void helper(void) { compute(1); }

int main(int argc, char **argv) {
    (void)argc;
    (void)argv;
    helper();
    return 0;
}
