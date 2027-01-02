#include "place.h"

/* Not over the icon, where the desktop does not say how big its bar is */
#define NEAR 16

static int within(int wanted, int size, int start, int room)
{
    return MAX(start, MIN(wanted, start + room - size));
}

GdkPoint place(GdkPoint at, int width, int height, GdkRectangle screen, GdkRectangle area, GdkWindowEdge *edge)
{
    at.x = CLAMP(at.x, screen.x, screen.x + screen.width - 1);
    at.y = CLAMP(at.y, screen.y, screen.y + screen.height - 1);
    int left = at.x - screen.x, top = at.y - screen.y;
    int right = screen.width - left, bottom = screen.height - top;
    int closest = MIN(MIN(left, right), MIN(top, bottom));
    GdkPoint to = {at.x - width / 2, at.y - height / 2};
    if (closest == bottom) {
        *edge = GDK_WINDOW_EDGE_SOUTH;
        to.y = at.y - NEAR - height;
    } else if (closest == top) {
        *edge = GDK_WINDOW_EDGE_NORTH;
        to.y = at.y + NEAR;
    } else if (closest == left) {
        *edge = GDK_WINDOW_EDGE_WEST;
        to.x = at.x + NEAR;
    } else {
        *edge = GDK_WINDOW_EDGE_EAST;
        to.x = at.x - NEAR - width;
    }
    to.x = within(to.x, width, area.x, area.width);
    to.y = within(to.y, height, area.y, area.height);
    return to;
}
