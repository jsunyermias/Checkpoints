#pragma once

#include <gtk/gtk.h>

#define MENU_PATH "/MenuBar"

/* Gives a menu to the trays that draw the menus themselves, as the one of XFCE, with com.canonical.dbusmenu.
 * Only its own items, without other menus inside. */
void menu_export(GDBusConnection *bus, GtkWidget *menu);
