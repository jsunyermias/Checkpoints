// What is known to be sent by Plasma, with the real place of the icon.
#include "place.h"

#include <QDebug>

static int failed = 0;

static void check(const QPoint &sent, const QPoint &icon, const QList<Output> &outputs)
{
    if (const QPoint got = unscaled(sent, outputs); (got - icon).manhattanLength() > 1) {
        qWarning() << sent << "gives" << got << "and not" << icon;
        ++failed;
    }
}

int main()
{
    check({1116, 769}, {1116, 769}, {{{0, 0, 1280, 800}, 1}});
    check({1674, 1154}, {1116, 769}, {{{0, 0, 1280, 800}, 1.5}});
    // Two screens, the one with the bar at the right and lower
    check({3128, 1338}, {2332, 769}, {{{0, 0, 1536, 960}, 1.25}, {{1536, 200, 960, 600}, 2}});
    check({3036, 1169}, {3036, 1169}, {{{0, 0, 1280, 800}, 1.5}, {{1280, 0, 1920, 1200}, 1}});
    // It could be in the middle of the second one
    check({1700, 1160}, {1133, 773}, {{{0, 0, 1280, 800}, 1.5}, {{1280, 0, 1920, 1900}, 1}});
    // Nowhere
    check({9000, 9000}, {9000, 9000}, {{{0, 0, 1280, 800}, 1}});
    return failed;
}
