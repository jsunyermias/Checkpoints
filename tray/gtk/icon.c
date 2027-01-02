#include "icon.h"
#include "menu.h"

#include <gdk/gdkwayland.h>
#include <unistd.h>

/* It is the only way to be in the tray of X11, and GTK 3 is not going to change */
G_GNUC_BEGIN_IGNORE_DEPRECATIONS

#define WATCHER "org.kde.StatusNotifierWatcher"

static const char XML[] =
    "<node><interface name='org.kde.StatusNotifierItem'>"
    "<property name='Category' type='s' access='read'/>"
    "<property name='Id' type='s' access='read'/>"
    "<property name='Title' type='s' access='read'/>"
    "<property name='Status' type='s' access='read'/>"
    "<property name='WindowId' type='i' access='read'/>"
    "<property name='IconName' type='s' access='read'/>"
    "<property name='IconPixmap' type='a(iiay)' access='read'/>"
    "<property name='ItemIsMenu' type='b' access='read'/>"
    "<property name='Menu' type='o' access='read'/>"
    "<property name='ToolTip' type='(sa(iiay)ss)' access='read'/>"
    "<method name='Activate'><arg type='i' direction='in'/><arg type='i' direction='in'/></method>"
    "<method name='SecondaryActivate'><arg type='i' direction='in'/><arg type='i' direction='in'/></method>"
    "<method name='ContextMenu'><arg type='i' direction='in'/><arg type='i' direction='in'/></method>"
    "<method name='Scroll'><arg type='i' direction='in'/><arg type='s' direction='in'/></method>"
    "</interface></node>";

static struct {
    const char *id, *name;
    IconUsed open;
    GtkWidget *menu;
    char *bus_name;
    GtkStatusIcon *old;
    gboolean registered;
} icon;

/* The image in the sizes of the trays, with alpha first. The name would not be found everywhere. */
static GVariant *pixmaps(void)
{
    static const int sizes[] = {16, 22, 24, 32, 48, 64};
    GVariantBuilder all;
    g_variant_builder_init(&all, G_VARIANT_TYPE("a(iiay)"));
    for (gsize i = 0; i < G_N_ELEMENTS(sizes); i++) {
        g_autoptr(GdkPixbuf) found = gtk_icon_theme_load_icon(gtk_icon_theme_get_default(), icon.id, sizes[i], GTK_ICON_LOOKUP_FORCE_SIZE, NULL);
        if (!found) {
            continue;
        }
        g_autoptr(GdkPixbuf) image = gdk_pixbuf_add_alpha(found, FALSE, 0, 0, 0);
        int width = gdk_pixbuf_get_width(image), height = gdk_pixbuf_get_height(image), stride = gdk_pixbuf_get_rowstride(image);
        const guchar *from = gdk_pixbuf_read_pixels(image);
        g_autofree guchar *to = g_malloc((gsize)width * height * 4);
        for (int y = 0; y < height; y++) {
            for (int x = 0; x < width; x++) {
                const guchar *p = from + y * stride + x * 4;
                guchar *q = to + (y * width + x) * 4;
                q[0] = p[3], q[1] = p[0], q[2] = p[1], q[3] = p[2];
            }
        }
        g_variant_builder_add(&all, "(ii@ay)", width, height, g_variant_new_fixed_array(G_VARIANT_TYPE_BYTE, to, (gsize)width * height * 4, 1));
    }
    return g_variant_builder_end(&all);
}

static GVariant *get(GDBusConnection *bus, const char *sender, const char *path, const char *interface, const char *name, GError **error, gpointer data)
{
    (void)bus, (void)sender, (void)path, (void)interface, (void)error, (void)data;
    if (g_str_equal(name, "Category")) return g_variant_new_string("ApplicationStatus");
    if (g_str_equal(name, "Id")) return g_variant_new_string(icon.id);
    if (g_str_equal(name, "Title")) return g_variant_new_string(icon.name);
    if (g_str_equal(name, "Status")) return g_variant_new_string("Active");
    if (g_str_equal(name, "WindowId")) return g_variant_new_int32(0);
    if (g_str_equal(name, "IconName")) return g_variant_new_string("");
    if (g_str_equal(name, "IconPixmap")) return pixmaps();
    if (g_str_equal(name, "Menu")) return g_variant_new_object_path(MENU_PATH);
    if (g_str_equal(name, "ItemIsMenu")) return g_variant_new_boolean(FALSE);
    return g_variant_new("(s@a(iiay)ss)", "", g_variant_new_array(G_VARIANT_TYPE("(iiay)"), NULL, 0), icon.name, "");
}

static void call(GDBusConnection *bus, const char *sender, const char *path, const char *interface, const char *name, GVariant *values, GDBusMethodInvocation *invocation, gpointer data)
{
    (void)bus, (void)sender, (void)path, (void)interface, (void)data;
    if (g_str_equal(name, "ContextMenu") && !GDK_IS_WAYLAND_DISPLAY(gdk_display_get_default())) {
        /* For the trays that do not draw it. In Wayland there is nothing of its own there to put it on. */
        gtk_menu_popup(GTK_MENU(icon.menu), NULL, NULL, NULL, NULL, 3, GDK_CURRENT_TIME);
    } else if (!g_str_equal(name, "Scroll")) {
        int x, y;
        g_variant_get(values, "(ii)", &x, &y);
        icon.open(x, y);
    }
    g_dbus_method_invocation_return_value(invocation, NULL);
}

static void old_open(void) { icon.open(0, 0); }

static void old_menu(GtkStatusIcon *old, guint button, guint time)
{
    gtk_menu_popup(GTK_MENU(icon.menu), NULL, NULL, gtk_status_icon_position_menu, old, button, time);
}

/* The tray of X11, if nothing has the icon in the other way. */
static gboolean settle(gpointer data)
{
    (void)data;
    if (!icon.registered && !icon.old) {
        icon.old = gtk_status_icon_new_from_icon_name(icon.id);
        gtk_status_icon_set_title(icon.old, icon.name);
        gtk_status_icon_set_tooltip_text(icon.old, icon.name);
        g_signal_connect(icon.old, "activate", G_CALLBACK(old_open), NULL);
        g_signal_connect(icon.old, "popup-menu", G_CALLBACK(old_menu), NULL);
    }
    if (icon.old) {
        gtk_status_icon_set_visible(icon.old, !icon.registered);
    }
    return G_SOURCE_REMOVE;
}

static void registered(GObject *bus, GAsyncResult *result, gpointer data)
{
    (void)data;
    g_autoptr(GVariant) done = g_dbus_connection_call_finish(G_DBUS_CONNECTION(bus), result, NULL);
    icon.registered = done != NULL;
    settle(NULL);
}

static void tell_watcher(GDBusConnection *bus)
{
    g_dbus_connection_call(bus, WATCHER, "/StatusNotifierWatcher", WATCHER, "RegisterStatusNotifierItem", g_variant_new("(s)", icon.bus_name),
        NULL, G_DBUS_CALL_FLAGS_NO_AUTO_START, -1, NULL, registered, NULL);
}

/* Each time that the panel of the desktop starts */
static void watcher_appeared(GDBusConnection *bus, const char *name, const char *owner, gpointer data)
{
    (void)name, (void)owner, (void)data;
    tell_watcher(bus);
}

static void watcher_vanished(GDBusConnection *bus, const char *name, gpointer data)
{
    (void)bus, (void)name, (void)data;
    icon.registered = FALSE;
    /* It may be starting, as the rest of the session */
    g_timeout_add_seconds(2, settle, NULL);
}

static void named(GDBusConnection *bus, const char *name, gpointer data)
{
    (void)name, (void)data;
    g_bus_watch_name_on_connection(bus, WATCHER, G_BUS_NAME_WATCHER_FLAGS_NONE, watcher_appeared, watcher_vanished, NULL, NULL);
}

static void connected(GDBusConnection *bus, const char *name, gpointer data)
{
    (void)name, (void)data;
    static const GDBusInterfaceVTable table = {.method_call = call, .get_property = get};
    g_autoptr(GDBusNodeInfo) info = g_dbus_node_info_new_for_xml(XML, NULL);
    g_dbus_connection_register_object(bus, "/StatusNotifierItem", info->interfaces[0], &table, NULL, NULL, NULL);
    menu_export(bus, icon.menu);
}

void icon_start(const char *id, const char *name, IconUsed open, GtkWidget *menu)
{
    icon.id = id, icon.name = name, icon.open = open, icon.menu = menu;
    icon.bus_name = g_strdup_printf("org.kde.StatusNotifierItem-%d-1", (int)getpid());
    g_bus_own_name(G_BUS_TYPE_SESSION, icon.bus_name, G_BUS_NAME_OWNER_FLAGS_NONE, connected, named, NULL, NULL, NULL);
}
G_GNUC_END_IGNORE_DEPRECATIONS
