#pragma once

#include <gdk/gdk.h>

/* Where a panel of that size goes: beside that point, from the edge of the screen where the bar is, and
 * inside the area without bars. */
GdkPoint place(GdkPoint at, int width, int height, GdkRectangle screen, GdkRectangle area, GdkWindowEdge *edge);
