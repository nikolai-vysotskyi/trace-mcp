#ifndef WIDGET_HPP
#define WIDGET_HPP

#include <string>

namespace ui {

class Widget {
public:
    virtual void draw() = 0;
    void show() { render(); }
    int width;
private:
    void layout();
};

struct Tooltip {
    std::string text;
};

enum class Align : int {
    Left,
    Right
};

template<typename T>
class Box {
public:
    T value;
    T get() { return fetch(); }
};

using Name = std::string;

} // namespace ui

using namespace ui;

#endif
