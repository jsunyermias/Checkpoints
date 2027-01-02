#include "place.h"

static void check(GdkPoint at, GdkRectangle screen, GdkRectangle area, GdkPoint wanted, GdkWindowEdge where)
{
    GdkWindowEdge edge;
    GdkPoint got = place(at, 400, 500, screen, area, &edge);
    g_assert_cmpint(got.x, ==, wanted.x);
    g_assert_cmpint(got.y, ==, wanted.y);
    g_assert_cmpint(edge, ==, where);
}

int main(void)
{
    GdkRectangle screen = {0, 0, 1280, 800};
    /* The bar below, above, at the left and at the right */
    check((GdkPoint){1200, 785}, screen, (GdkRectangle){0, 0, 1280, 770}, (GdkPoint){880, 269}, GDK_WINDOW_EDGE_SOUTH);
    check((GdkPoint){600, 10}, screen, (GdkRectangle){0, 30, 1280, 770}, (GdkPoint){400, 30}, GDK_WINDOW_EDGE_NORTH);
    check((GdkPoint){15, 400}, screen, (GdkRectangle){40, 0, 1240, 800}, (GdkPoint){40, 150}, GDK_WINDOW_EDGE_WEST);
    check((GdkPoint){1265, 700}, screen, (GdkRectangle){0, 0, 1240, 800}, (GdkPoint){840, 300}, GDK_WINDOW_EDGE_EAST);
    /* A bar that hides: it is not known how big it is */
    check((GdkPoint){600, 790}, screen, screen, (GdkPoint){400, 274}, GDK_WINDOW_EDGE_SOUTH);
    /* In the second screen */
    screen = (GdkRectangle){1280, 200, 1000, 700};
    check((GdkPoint){1300, 890}, screen, (GdkRectangle){1280, 200, 1000, 670}, (GdkPoint){1280, 370}, GDK_WINDOW_EDGE_SOUTH);
    return 0;
}
