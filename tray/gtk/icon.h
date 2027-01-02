#pragma once

#include <gtk/gtk.h>

/* The icon in the tray: with StatusNotifierItem, as XFCE, or otherwise in the tray of X11, as LXDE. The
 * function gets where it was used, which in X11 is where the pointer is. */
typedef void (*IconUsed)(int x, int y);

void icon_start(const char *id, const char *name, IconUsed open, GtkWidget *menu);
