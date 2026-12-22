#ifndef POINT_H
#define POINT_H

#include "config.h"

struct Point {
    int x;
    int y;
};

int point_area(const struct Point *p);

#endif
