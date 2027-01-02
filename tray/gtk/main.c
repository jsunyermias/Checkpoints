/* The icon and the panel of Checkpoints in the system tray, for XFCE and LXDE: with GTK 3 and the theme of
 * the user, as those desktops. `snapper-gtk --tray` starts it and does what is asked for here (see
 * core/src/tray.rs): what one says to the other are lines of JSON, in the standard input and output. */
#include "icon.h"
#include "place.h"

#include <gio/gunixinputstream.h>
#include <gtk-layer-shell.h>
#include <json-glib/json-glib.h>
#include <stdio.h>
#include <unistd.h>

#define WIDTH 400

static struct {
    JsonObject *texts;
    GtkWidget *window, *list, *scroll, *content, *question, *title, *text, *accept, *cancel, *menu;
    /* What is seen, not to draw it again if it did not change */
    char *seen;
    GdkPoint at;
    /* It waits for something to show */
    gboolean waiting;
    gboolean wayland;
    /* When it was closed by using something else, which may have been the icon */
    gint64 closed;
} panel;

static const char *text(const char *key)
{
    return json_object_get_string_member_with_default(panel.texts, key, "");
}

/* ── What is said to the other program ── */

static void tell(JsonObject *what)
{
    g_autoptr(JsonNode) node = json_node_init_object(json_node_alloc(), what);
    g_autofree char *line = json_to_string(node, FALSE);
    puts(line);
    fflush(stdout);
}

static JsonObject *action(const char *name, const char *config, gint64 number)
{
    JsonObject *what = json_object_new();
    json_object_set_string_member(what, "do", name);
    if (config) {
        json_object_set_string_member(what, "config", config);
    }
    if (number >= 0) {
        json_object_set_int_member(what, "number", number);
    }
    return what;
}

static void tell_simple(const char *name)
{
    g_autoptr(JsonObject) what = action(name, NULL, -1);
    tell(what);
}

/* ── The window ── */

static void hide_panel(void)
{
    if (!gtk_widget_get_visible(panel.window)) {
        return;
    }
    if (!panel.wayland) {
        gdk_seat_ungrab(gdk_display_get_default_seat(gtk_widget_get_display(panel.window)));
    }
    gtk_widget_hide(panel.window);
    gtk_widget_hide(panel.question);
    gtk_widget_show(panel.list);
    panel.closed = g_get_monotonic_time();
    tell_simple("hide");
}

static void arrange(void)
{
    GdkDisplay *display = gtk_widget_get_display(panel.window);
    GdkMonitor *monitor = gdk_display_get_monitor_at_point(display, panel.at.x, panel.at.y);
    GdkRectangle screen, area;
    gdk_monitor_get_geometry(monitor, &screen);
    gdk_monitor_get_workarea(monitor, &area);
    /* As long as what it has, up to half of the screen */
    GtkRequisition size;
    gtk_widget_get_preferred_size(panel.content, NULL, &size);
    /* As the minimum, which is what a window of Wayland gets */
    g_object_set(panel.scroll, "min-content-height", MIN(size.height, MAX(200, screen.height / 2)), NULL);
    gtk_widget_get_preferred_size(gtk_bin_get_child(GTK_BIN(panel.window)), NULL, &size);
    GdkWindowEdge edge;
    GdkPoint to = place(panel.at, size.width, size.height, screen, panel.wayland ? screen : area, &edge);
    /* As small as it can be, which is that size */
    gtk_window_resize(GTK_WINDOW(panel.window), 1, 1);
    if (!panel.wayland) {
        gtk_window_move(GTK_WINDOW(panel.window), to.x, to.y);
        return;
    }
    /* From the edge of the bar, whatever its size is */
    GtkWindow *window = GTK_WINDOW(panel.window);
    gboolean vertical = edge == GDK_WINDOW_EDGE_NORTH || edge == GDK_WINDOW_EDGE_SOUTH;
    gtk_layer_set_monitor(window, monitor);
    gtk_layer_set_anchor(window, GTK_LAYER_SHELL_EDGE_TOP, edge != GDK_WINDOW_EDGE_SOUTH);
    gtk_layer_set_anchor(window, GTK_LAYER_SHELL_EDGE_BOTTOM, edge == GDK_WINDOW_EDGE_SOUTH);
    gtk_layer_set_anchor(window, GTK_LAYER_SHELL_EDGE_LEFT, edge != GDK_WINDOW_EDGE_EAST);
    gtk_layer_set_anchor(window, GTK_LAYER_SHELL_EDGE_RIGHT, edge == GDK_WINDOW_EDGE_EAST);
    gtk_layer_set_margin(window, GTK_LAYER_SHELL_EDGE_LEFT, vertical ? to.x - screen.x : 0);
    gtk_layer_set_margin(window, GTK_LAYER_SHELL_EDGE_TOP, vertical ? 0 : to.y - screen.y);
}

/* As a menu: everything that is used outside closes it. The bar may still have the pointer. */
static gboolean grab(gpointer data)
{
    int tries = GPOINTER_TO_INT(data);
    if (!gtk_widget_get_visible(panel.window)) {
        return G_SOURCE_REMOVE;
    }
    GdkSeat *seat = gdk_display_get_default_seat(gtk_widget_get_display(panel.window));
    if (gdk_seat_grab(seat, gtk_widget_get_window(panel.window), GDK_SEAT_CAPABILITY_ALL, TRUE, NULL, NULL, NULL, NULL) != GDK_GRAB_SUCCESS) {
        if (tries < 20) {
            g_timeout_add(50, grab, GINT_TO_POINTER(tries + 1));
        } else {
            /* Otherwise nothing would close it */
            hide_panel();
        }
    }
    return G_SOURCE_REMOVE;
}

/* Once it has what it shows, as its size depends on it. */
static void open_panel(void)
{
    if (!panel.waiting) {
        return;
    }
    panel.waiting = FALSE;
    gtk_adjustment_set_value(gtk_scrolled_window_get_vadjustment(GTK_SCROLLED_WINDOW(panel.scroll)), 0);
    arrange();
    gtk_widget_show(panel.window);
    if (!panel.wayland) {
        grab(GINT_TO_POINTER(0));
    }
}

/* In X11 the pointer is where the icon was used. In Wayland only the desktop knows it. */
static GdkPoint used_at(int x, int y)
{
    if (!panel.wayland) {
        gdk_device_get_position(gdk_seat_get_pointer(gdk_display_get_default_seat(gdk_display_get_default())), NULL, &x, &y);
    }
    return (GdkPoint){x, y};
}

static void toggle(int x, int y)
{
    if (gtk_widget_get_visible(panel.window)) {
        hide_panel();
    } else if (g_get_monotonic_time() - panel.closed > 300000) {
        panel.at = used_at(x, y);
        panel.waiting = TRUE;
        tell_simple("show");
    }
}

static gboolean pressed(GtkWidget *window, GdkEventButton *event)
{
    GtkAllocation size;
    int x, y;
    gtk_widget_get_allocation(window, &size);
    gdk_window_get_origin(gtk_widget_get_window(window), &x, &y);
    if (event->x_root < x || event->y_root < y || event->x_root >= x + size.width || event->y_root >= y + size.height) {
        hide_panel();
        return GDK_EVENT_STOP;
    }
    return GDK_EVENT_PROPAGATE;
}

static void answer(gboolean yes)
{
    gtk_widget_hide(panel.question);
    gtk_widget_show(panel.list);
    tell_simple(yes ? "accept" : "cancel");
    arrange();
}

static gboolean key(GtkWidget *window, GdkEventKey *event)
{
    if (event->keyval == GDK_KEY_Escape) {
        if (gtk_widget_get_visible(panel.question)) {
            answer(FALSE);
        } else {
            hide_panel();
        }
        return GDK_EVENT_STOP;
    }
    /* The window manager does not give the focus to a window like this */
    return gtk_window_propagate_key_event(GTK_WINDOW(window), event) || gtk_bindings_activate_event(G_OBJECT(window), event);
}

static gboolean unfocused(void)
{
    if (panel.wayland) {
        hide_panel();
    }
    return GDK_EVENT_PROPAGATE;
}

/* ── What is in it ── */

static void use(GtkWidget *widget)
{
    JsonObject *what = g_object_get_data(G_OBJECT(widget), "action");
    const char *name = json_object_get_string_member(what, "do");
    tell(what);
    /* These go on in another window */
    if (g_str_equal(name, "open") || g_str_equal(name, "new") || g_str_equal(name, "explore")) {
        hide_panel();
    }
}

static void set_action(GtkWidget *widget, JsonObject *what)
{
    g_object_set_data_full(G_OBJECT(widget), "action", what, (GDestroyNotify)json_object_unref);
}

/* The first one that a theme has. The old ones inside GTK, which are not files, are the last resort. */
static const char *themed(const char *const *names)
{
    for (int i = 0; names[i]; i++) {
        g_autoptr(GtkIconInfo) info = gtk_icon_theme_lookup_icon(gtk_icon_theme_get_default(), names[i], 16, 0);
        const char *file = info ? gtk_icon_info_get_filename(info) : NULL;
        if (file && !g_str_has_prefix(file, "/org/gtk/")) {
            return names[i];
        }
    }
    return names[0];
}

static GtkWidget *image(const char *const *names)
{
    GtkWidget *image = gtk_image_new_from_icon_name(themed(names), GTK_ICON_SIZE_MENU);
    /* Also those that only exist bigger */
    gtk_image_set_pixel_size(GTK_IMAGE(image), 16);
    return image;
}

static GtkWidget *button(const char *const *icons, const char *name, JsonObject *what)
{
    GtkWidget *button = gtk_button_new();
    gtk_button_set_image(GTK_BUTTON(button), image(icons));
    gtk_button_set_relief(GTK_BUTTON(button), GTK_RELIEF_NONE);
    gtk_widget_set_tooltip_text(button, text(name));
    gtk_widget_set_valign(button, GTK_ALIGN_CENTER);
    atk_object_set_name(gtk_widget_get_accessible(button), text(name));
    set_action(button, what);
    g_signal_connect(button, "clicked", G_CALLBACK(use), NULL);
    return button;
}

static GtkWidget *label(const char *text, const char *style)
{
    GtkWidget *label = gtk_label_new(text);
    gtk_label_set_xalign(GTK_LABEL(label), 0);
    if (style) {
        gtk_style_context_add_class(gtk_widget_get_style_context(label), style);
    }
    return label;
}

static GtkWidget *bold(const char *text)
{
    GtkWidget *bold = label(text, NULL);
    g_autoptr(PangoAttrList) attributes = pango_attr_list_new();
    pango_attr_list_insert(attributes, pango_attr_weight_new(PANGO_WEIGHT_BOLD));
    gtk_label_set_attributes(GTK_LABEL(bold), attributes);
    return bold;
}

static GtkWidget *elided(const char *text)
{
    GtkWidget *elided = label(text, NULL);
    gtk_label_set_ellipsize(GTK_LABEL(elided), PANGO_ELLIPSIZE_END);
    gtk_widget_set_hexpand(elided, TRUE);
    return elided;
}

static void row_used(GtkListBox *list, GtkListBoxRow *row)
{
    (void)list;
    use(GTK_WIDGET(row));
}

static GtkWidget *add_row(GtkWidget *list, JsonObject *what)
{
    GtkWidget *row = gtk_list_box_row_new(), *line = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 6);
    gtk_widget_set_margin_start(line, 12);
    gtk_widget_set_margin_end(line, 4);
    gtk_widget_set_size_request(line, -1, 26);
    gtk_container_add(GTK_CONTAINER(row), line);
    gtk_container_add(GTK_CONTAINER(list), row);
    set_action(row, what);
    return line;
}

static void add(GtkWidget *to, GtkWidget *child) { gtk_container_add(GTK_CONTAINER(to), child); }

static const char *const NEW[] = {"list-add", "list-add-symbolic", NULL};
static const char *const CLEAN[] = {"edit-clear", "edit-clear-all", "edit-clear-all-symbolic", NULL};
static const char *const EXPLORE[] = {"folder-open", "folder-open-symbolic", "folder", NULL};
static const char *const DELETE[] = {"edit-delete", "user-trash-symbolic", "edit-delete-symbolic", NULL};
static const char *const REFRESH[] = {"view-refresh", "view-refresh-symbolic", NULL};
static const char *const WARNING[] = {"dialog-warning", "dialog-warning-symbolic", NULL};

static void add_config(JsonObject *config)
{
    const char *name = json_object_get_string_member_with_default(config, "name", "");
    const char *error = json_object_get_string_member_with_default(config, "error", NULL);
    GtkWidget *head = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 6), *line = gtk_separator_new(GTK_ORIENTATION_HORIZONTAL);
    gtk_widget_set_margin_start(head, 6);
    gtk_widget_set_margin_end(head, 4);
    gtk_widget_set_margin_top(head, 4);
    gtk_widget_set_hexpand(line, TRUE);
    gtk_widget_set_valign(line, GTK_ALIGN_CENTER);
    add(head, bold(name));
    add(head, line);
    add(panel.content, head);
    GtkWidget *list = gtk_list_box_new();
    gtk_list_box_set_selection_mode(GTK_LIST_BOX(list), GTK_SELECTION_NONE);
    g_signal_connect(list, "row-activated", G_CALLBACK(row_used), NULL);
    add(panel.content, list);
    if (error) {
        add(add_row(list, action("open", name, -1)), elided(error));
        return;
    }
    GtkWidget *clean = button(CLEAN, "clean", action("clean", name, -1));
    gtk_widget_set_sensitive(clean, json_object_get_boolean_member_with_default(config, "clean", FALSE));
    add(head, button(NEW, "new", action("new", name, -1)));
    add(head, clean);
    JsonArray *rows = json_object_get_array_member(config, "rows");
    guint count = rows ? json_array_get_length(rows) : 0;
    if (count == 0) {
        GtkWidget *none = label(text("empty"), "dim-label");
        g_object_set(none, "margin", 6, "margin-start", 12, NULL);
        add(panel.content, none);
    }
    for (guint i = 0; i < count; i++) {
        JsonObject *entry = json_array_get_object_element(rows, i);
        gint64 number = json_object_get_int_member(entry, "number");
        GtkWidget *row = add_row(list, action("open", name, number));
        add(row, label(json_object_get_string_member_with_default(entry, "label", ""), "dim-label"));
        add(row, elided(json_object_get_string_member_with_default(entry, "title", "")));
        add(row, label(json_object_get_string_member_with_default(entry, "when", ""), "dim-label"));
        add(row, button(EXPLORE, "explore", action("explore", name, number)));
        add(row, button(DELETE, "delete", action("delete", name, number)));
    }
    const char *more = json_object_get_string_member_with_default(config, "more", "");
    if (*more) {
        add(add_row(list, action("more", name, -1)), label(more, "dim-label"));
    }
}

static void clear(void)
{
    g_autoptr(GList) children = gtk_container_get_children(GTK_CONTAINER(panel.content));
    for (GList *child = children; child; child = child->next) {
        gtk_widget_destroy(child->data);
    }
}

static void drawn(void)
{
    gtk_widget_show_all(panel.content);
    if (gtk_widget_get_visible(panel.window)) {
        arrange();
    }
    open_panel();
}

static void build(void)
{
    panel.wayland = gtk_layer_is_supported();
    panel.window = gtk_window_new(panel.wayland ? GTK_WINDOW_TOPLEVEL : GTK_WINDOW_POPUP);
    GtkWindow *window = GTK_WINDOW(panel.window);
    gtk_window_set_title(window, text("name"));
    /* With the shadow that the desktop gives to the menus */
    gtk_window_set_type_hint(window, GDK_WINDOW_TYPE_HINT_POPUP_MENU);
    if (panel.wayland) {
        gtk_layer_init_for_window(window);
        gtk_layer_set_namespace(window, "checkpoints-tray");
        gtk_layer_set_layer(window, GTK_LAYER_SHELL_LAYER_TOP);
        gtk_layer_set_keyboard_mode(window, GTK_LAYER_SHELL_KEYBOARD_MODE_ON_DEMAND);
    }
    gtk_widget_add_events(panel.window, GDK_BUTTON_PRESS_MASK | GDK_KEY_PRESS_MASK | GDK_FOCUS_CHANGE_MASK);
    g_signal_connect(panel.window, "button-press-event", G_CALLBACK(pressed), NULL);
    g_signal_connect(panel.window, "key-press-event", G_CALLBACK(key), NULL);
    g_signal_connect(panel.window, "focus-out-event", G_CALLBACK(unfocused), NULL);
    g_signal_connect(panel.window, "delete-event", G_CALLBACK(gtk_widget_hide_on_delete), NULL);

    GtkWidget *frame = gtk_frame_new(NULL), *all = gtk_box_new(GTK_ORIENTATION_VERTICAL, 0);
    gtk_frame_set_shadow_type(GTK_FRAME(frame), GTK_SHADOW_OUT);
    gtk_widget_set_size_request(frame, WIDTH, -1);
    add(panel.window, frame);
    add(frame, all);

    panel.list = gtk_box_new(GTK_ORIENTATION_VERTICAL, 0);
    GtkWidget *head = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 0);
    g_object_set(head, "margin", 4, NULL);
    GtkWidget *app = gtk_button_new_with_label(text("open"));
    const char *own[] = {text("id"), NULL};
    gtk_button_set_image(GTK_BUTTON(app), image(own));
    gtk_button_set_always_show_image(GTK_BUTTON(app), TRUE);
    gtk_button_set_relief(GTK_BUTTON(app), GTK_RELIEF_NONE);
    set_action(app, action("open", NULL, -1));
    g_signal_connect(app, "clicked", G_CALLBACK(use), NULL);
    gtk_box_pack_start(GTK_BOX(head), app, FALSE, FALSE, 0);
    gtk_box_pack_end(GTK_BOX(head), button(REFRESH, "refresh", action("refresh", NULL, -1)), FALSE, FALSE, 0);
    panel.scroll = gtk_scrolled_window_new(NULL, NULL);
    gtk_scrolled_window_set_policy(GTK_SCROLLED_WINDOW(panel.scroll), GTK_POLICY_NEVER, GTK_POLICY_AUTOMATIC);
    /* As the scroll bars of these desktops, which do not hide */
    gtk_scrolled_window_set_overlay_scrolling(GTK_SCROLLED_WINDOW(panel.scroll), FALSE);
    panel.content = gtk_box_new(GTK_ORIENTATION_VERTICAL, 0);
    gtk_style_context_add_class(gtk_widget_get_style_context(panel.content), GTK_STYLE_CLASS_VIEW);
    add(panel.scroll, panel.content);
    add(panel.list, head);
    add(panel.list, gtk_separator_new(GTK_ORIENTATION_HORIZONTAL));
    gtk_box_pack_start(GTK_BOX(panel.list), panel.scroll, TRUE, TRUE, 0);
    add(all, panel.list);

    panel.question = gtk_box_new(GTK_ORIENTATION_VERTICAL, 12);
    g_object_set(panel.question, "margin", 12, NULL);
    GtkWidget *what = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 12), *words = gtk_box_new(GTK_ORIENTATION_VERTICAL, 6);
    GtkWidget *sign = gtk_image_new_from_icon_name(themed(WARNING), GTK_ICON_SIZE_DIALOG);
    gtk_widget_set_valign(sign, GTK_ALIGN_START);
    panel.title = bold("");
    panel.text = label("", NULL);
    GtkWidget *texts[] = {panel.title, panel.text};
    for (int i = 0; i < 2; i++) {
        gtk_label_set_line_wrap(GTK_LABEL(texts[i]), TRUE);
        gtk_label_set_max_width_chars(GTK_LABEL(texts[i]), 40);
        add(words, texts[i]);
    }
    add(what, sign);
    add(what, words);
    add(panel.question, what);
    GtkWidget *answers = gtk_button_box_new(GTK_ORIENTATION_HORIZONTAL);
    gtk_button_box_set_layout(GTK_BUTTON_BOX(answers), GTK_BUTTONBOX_END);
    gtk_box_set_spacing(GTK_BOX(answers), 6);
    panel.cancel = gtk_button_new_with_label(text("cancel"));
    panel.accept = gtk_button_new_with_label("");
    gtk_style_context_add_class(gtk_widget_get_style_context(panel.accept), GTK_STYLE_CLASS_DESTRUCTIVE_ACTION);
    g_signal_connect_swapped(panel.cancel, "clicked", G_CALLBACK(answer), GINT_TO_POINTER(FALSE));
    g_signal_connect_swapped(panel.accept, "clicked", G_CALLBACK(answer), GINT_TO_POINTER(TRUE));
    add(answers, panel.cancel);
    add(answers, panel.accept);
    add(panel.question, answers);
    add(all, panel.question);
    gtk_widget_show_all(frame);
    gtk_widget_hide(panel.question);

    panel.menu = gtk_menu_new();
    GtkWidget *open = gtk_menu_item_new_with_label(text("open")), *shown = gtk_check_menu_item_new_with_label(text("shown"));
    gtk_check_menu_item_set_active(GTK_CHECK_MENU_ITEM(shown), TRUE);
    g_signal_connect_swapped(open, "activate", G_CALLBACK(tell_simple), "open");
    g_signal_connect_swapped(shown, "activate", G_CALLBACK(tell_simple), "quit");
    add(panel.menu, open);
    add(panel.menu, gtk_separator_menu_item_new());
    add(panel.menu, shown);
    g_signal_connect(panel.menu, "show", G_CALLBACK(hide_panel), NULL);
    gtk_widget_show_all(panel.menu);
}

static void start(JsonObject *texts)
{
    panel.texts = json_object_ref(texts);
    g_set_application_name(text("name"));
    gtk_window_set_default_icon_name(text("id"));
    gtk_widget_set_default_direction(json_object_get_boolean_member_with_default(texts, "rtl", FALSE) ? GTK_TEXT_DIR_RTL : GTK_TEXT_DIR_LTR);
    if (g_str_equal(text("appearance"), "dark")) {
        g_object_set(gtk_settings_get_default(), "gtk-application-prefer-dark-theme", TRUE, NULL);
    }
    build();
    icon_start(text("id"), text("name"), toggle, panel.menu);
}

static void hear(const char *line)
{
    g_autoptr(JsonNode) node = json_from_string(line, NULL);
    if (!node || !JSON_NODE_HOLDS_OBJECT(node)) {
        return;
    }
    JsonObject *what = json_node_get_object(node);
    const char *is = json_object_get_string_member_with_default(what, "is", "");
    if (!panel.texts) {
        if (g_str_equal(is, "texts")) {
            start(what);
        }
    } else if (g_str_equal(is, "question")) {
        if (gtk_widget_get_visible(panel.window)) {
            gtk_label_set_text(GTK_LABEL(panel.title), json_object_get_string_member_with_default(what, "title", ""));
            gtk_label_set_text(GTK_LABEL(panel.text), json_object_get_string_member_with_default(what, "text", ""));
            gtk_button_set_label(GTK_BUTTON(panel.accept), json_object_get_string_member_with_default(what, "accept", ""));
            gtk_widget_hide(panel.list);
            gtk_widget_show(panel.question);
            gtk_widget_grab_focus(panel.cancel);
            arrange();
        }
    } else if (g_strcmp0(panel.seen, line) == 0) {
        open_panel();
    } else {
        g_free(panel.seen);
        panel.seen = g_strdup(line);
        clear();
        if (g_str_equal(is, "note")) {
            GtkWidget *note = label(json_object_get_string_member_with_default(what, "text", ""), NULL);
            gtk_label_set_line_wrap(GTK_LABEL(note), TRUE);
            gtk_label_set_max_width_chars(GTK_LABEL(note), 40);
            g_object_set(note, "margin", 12, NULL);
            add(panel.content, note);
        } else if (g_str_equal(is, "configs")) {
            JsonArray *configs = json_object_get_array_member(what, "configs");
            for (guint i = 0; configs && i < json_array_get_length(configs); i++) {
                add_config(json_array_get_object_element(configs, i));
            }
        }
        drawn();
    }
}

static void next_line(GObject *input, GAsyncResult *result, gpointer data)
{
    (void)data;
    g_autofree char *line = g_data_input_stream_read_line_finish_utf8(G_DATA_INPUT_STREAM(input), result, NULL, NULL);
    if (!line) {
        /* The other one ended */
        gtk_main_quit();
        return;
    }
    hear(line);
    g_data_input_stream_read_line_async(G_DATA_INPUT_STREAM(input), G_PRIORITY_DEFAULT, NULL, next_line, NULL);
}

int main(int argc, char **argv)
{
    if (!gtk_init_check(&argc, &argv)) {
        g_printerr("checkpoints-tray-gtk: no display\n");
        return 1;
    }
    g_autoptr(GInputStream) from = g_unix_input_stream_new(STDIN_FILENO, FALSE);
    g_autoptr(GDataInputStream) input = g_data_input_stream_new(from);
    g_data_input_stream_read_line_async(input, G_PRIORITY_DEFAULT, NULL, next_line, NULL);
    gtk_main();
    return 0;
}
