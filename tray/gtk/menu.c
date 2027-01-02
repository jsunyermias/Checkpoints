#include "menu.h"

static const char XML[] =
    "<node><interface name='com.canonical.dbusmenu'>"
    "<property name='Version' type='u' access='read'/>"
    "<property name='TextDirection' type='s' access='read'/>"
    "<property name='Status' type='s' access='read'/>"
    "<property name='IconThemePath' type='as' access='read'/>"
    "<method name='GetLayout'><arg type='i' direction='in'/><arg type='i' direction='in'/><arg type='as' direction='in'/>"
    "<arg type='u' direction='out'/><arg type='(ia{sv}av)' direction='out'/></method>"
    "<method name='GetGroupProperties'><arg type='ai' direction='in'/><arg type='as' direction='in'/><arg type='a(ia{sv})' direction='out'/></method>"
    "<method name='GetProperty'><arg type='i' direction='in'/><arg type='s' direction='in'/><arg type='v' direction='out'/></method>"
    "<method name='Event'><arg type='i' direction='in'/><arg type='s' direction='in'/><arg type='v' direction='in'/><arg type='u' direction='in'/></method>"
    "<method name='EventGroup'><arg type='a(isvu)' direction='in'/><arg type='ai' direction='out'/></method>"
    "<method name='AboutToShow'><arg type='i' direction='in'/><arg type='b' direction='out'/></method>"
    "<method name='AboutToShowGroup'><arg type='ai' direction='in'/><arg type='ai' direction='out'/><arg type='ai' direction='out'/></method>"
    "<signal name='ItemsPropertiesUpdated'><arg type='a(ia{sv})'/><arg type='a(ias)'/></signal>"
    "<signal name='LayoutUpdated'><arg type='u'/><arg type='i'/></signal>"
    "<signal name='ItemActivationRequested'><arg type='i'/><arg type='u'/></signal>"
    "</interface></node>";

/* The items are numbered from 1, and 0 is the menu. */
static GtkWidget *item(GtkWidget *menu, int id)
{
    g_autoptr(GList) items = gtk_container_get_children(GTK_CONTAINER(menu));
    return id > 0 ? g_list_nth_data(items, id - 1) : NULL;
}

static GVariant *properties(GtkWidget *menu, int id)
{
    GtkWidget *what = item(menu, id);
    GVariantBuilder all;
    g_variant_builder_init(&all, G_VARIANT_TYPE_VARDICT);
    if (id == 0) {
        g_variant_builder_add(&all, "{sv}", "children-display", g_variant_new_string("submenu"));
    } else if (GTK_IS_SEPARATOR_MENU_ITEM(what)) {
        g_variant_builder_add(&all, "{sv}", "type", g_variant_new_string("separator"));
    } else if (what) {
        g_variant_builder_add(&all, "{sv}", "label", g_variant_new_string(gtk_menu_item_get_label(GTK_MENU_ITEM(what))));
        if (GTK_IS_CHECK_MENU_ITEM(what)) {
            g_variant_builder_add(&all, "{sv}", "toggle-type", g_variant_new_string("checkmark"));
            g_variant_builder_add(&all, "{sv}", "toggle-state", g_variant_new_int32(gtk_check_menu_item_get_active(GTK_CHECK_MENU_ITEM(what))));
        }
    }
    return g_variant_builder_end(&all);
}

static GVariant *layout(GtkWidget *menu, int id, gboolean inside)
{
    GVariantBuilder children;
    g_variant_builder_init(&children, G_VARIANT_TYPE("av"));
    for (int i = 1; id == 0 && inside && item(menu, i); i++) {
        g_variant_builder_add(&children, "v", layout(menu, i, FALSE));
    }
    return g_variant_new("(i@a{sv}av)", id, properties(menu, id), &children);
}

static void event(GtkWidget *menu, int id, const char *what)
{
    GtkWidget *used = item(menu, id);
    if (used && g_str_equal(what, "clicked")) {
        gtk_menu_item_activate(GTK_MENU_ITEM(used));
    }
}

static void call(GDBusConnection *bus, const char *sender, const char *path, const char *interface, const char *name, GVariant *values, GDBusMethodInvocation *invocation, gpointer menu)
{
    (void)bus, (void)sender, (void)path, (void)interface;
    GVariant *result = NULL;
    int id = 0;
    if (g_str_equal(name, "GetLayout")) {
        int depth;
        g_variant_get(values, "(iias)", &id, &depth, NULL);
        result = g_variant_new("(u@(ia{sv}av))", 1, layout(menu, id, depth != 0));
    } else if (g_str_equal(name, "GetGroupProperties")) {
        g_autoptr(GVariantIter) ids = NULL;
        g_variant_get(values, "(aias)", &ids, NULL);
        GVariantBuilder all;
        g_variant_builder_init(&all, G_VARIANT_TYPE("a(ia{sv})"));
        if (g_variant_iter_n_children(ids) == 0) {
            for (id = 0; id == 0 || item(menu, id); id++) {
                g_variant_builder_add(&all, "(i@a{sv})", id, properties(menu, id));
            }
        }
        while (g_variant_iter_next(ids, "i", &id)) {
            g_variant_builder_add(&all, "(i@a{sv})", id, properties(menu, id));
        }
        result = g_variant_new("(a(ia{sv}))", &all);
    } else if (g_str_equal(name, "GetProperty")) {
        const char *property;
        g_variant_get(values, "(i&s)", &id, &property);
        g_autoptr(GVariant) all = g_variant_ref_sink(properties(menu, id));
        g_autoptr(GVariant) value = g_variant_lookup_value(all, property, NULL);
        if (!value) {
            g_dbus_method_invocation_return_error(invocation, G_DBUS_ERROR, G_DBUS_ERROR_INVALID_ARGS, "No property “%s”", property);
            return;
        }
        result = g_variant_new("(v)", value);
    } else if (g_str_equal(name, "AboutToShow")) {
        result = g_variant_new("(b)", FALSE);
    } else if (g_str_equal(name, "AboutToShowGroup")) {
        result = g_variant_new("(aiai)", NULL, NULL);
    } else if (g_str_equal(name, "EventGroup")) {
        result = g_variant_new("(ai)", NULL);
    }
    g_dbus_method_invocation_return_value(invocation, result);
    /* Once it has its answer, as an event may end the program */
    const char *what;
    if (g_str_equal(name, "Event")) {
        g_variant_get(values, "(i&svu)", &id, &what, NULL, NULL);
        event(menu, id, what);
    } else if (g_str_equal(name, "EventGroup")) {
        g_autoptr(GVariantIter) events = NULL;
        g_variant_get(values, "(a(isvu))", &events);
        while (g_variant_iter_next(events, "(i&svu)", &id, &what, NULL, NULL)) {
            event(menu, id, what);
        }
    }
}

static GVariant *get(GDBusConnection *bus, const char *sender, const char *path, const char *interface, const char *name, GError **error, gpointer menu)
{
    (void)bus, (void)sender, (void)path, (void)interface, (void)error;
    if (g_str_equal(name, "Version")) return g_variant_new_uint32(3);
    if (g_str_equal(name, "TextDirection")) return g_variant_new_string(gtk_widget_get_direction(menu) == GTK_TEXT_DIR_RTL ? "rtl" : "ltr");
    if (g_str_equal(name, "Status")) return g_variant_new_string("normal");
    return g_variant_new_strv(NULL, 0);
}

void menu_export(GDBusConnection *bus, GtkWidget *menu)
{
    static const GDBusInterfaceVTable table = {.method_call = call, .get_property = get};
    g_autoptr(GDBusNodeInfo) info = g_dbus_node_info_new_for_xml(XML, NULL);
    g_dbus_connection_register_object(bus, MENU_PATH, info->interfaces[0], &table, menu, NULL, NULL);
}
