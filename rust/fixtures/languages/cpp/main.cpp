#include "widget.hpp"

namespace ui {
void Widget::show() { draw(); }
}

int add(int a, int b) { return a + b; }

int main() { return add(1, 2); }
