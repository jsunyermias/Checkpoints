// SPDX-License-Identifier: GPL-3.0-or-later
// The preferences, which GNOME opens from its Extensions application.

import Adw from "gi://Adw";
import Gio from "gi://Gio";
import Gtk from "gi://Gtk";

import {ExtensionPreferences, gettext as tr} from "resource:///org/gnome/Shell/Extensions/js/extensions/prefs.js";

/** A row to choose one of several `options` of a key: [value, label]. */
function choice(settings, key, title, options) {
    const row = new Adw.ComboRow({title, model: Gtk.StringList.new(options.map(([, label]) => label))});
    const show = () => {
        row.selected = options.findIndex(([value]) => value === settings.get_string(key));
    };
    show();
    settings.connect(`changed::${key}`, show);
    row.connect("notify::selected", () => settings.set_string(key, options[row.selected][0]));
    return row;
}

export default class CheckpointsPreferences extends ExtensionPreferences {
    fillPreferencesWindow(window) {
        // It lives as long as the window, and its rows with it
        const settings = window._settings = this.getSettings();
        const page = new Adw.PreferencesPage();
        const place = new Adw.PreferencesGroup();
        place.add(choice(settings, "location", tr("Show in"), [
            ["top-bar", tr("Top bar")],
            ["quick-settings", tr("Quick Settings")],
        ]));
        page.add(place);

        // The quick settings have their own width and style
        const bar = new Adw.PreferencesGroup({title: tr("Top bar")});
        const range = settings.settings_schema.get_key("width").get_range().deepUnpack()[1].deepUnpack();
        const width = new Adw.SpinRow({
            title: tr("Width in pixels"),
            adjustment: new Gtk.Adjustment({lower: range[0], upper: range[1], step_increment: 10, page_increment: 50}),
        });
        settings.bind("width", width, "value", Gio.SettingsBindFlags.DEFAULT);
        bar.add(width);
        bar.add(choice(settings, "appearance", tr("Appearance"), [
            ["default", tr("Same as GNOME")],
            ["light", tr("Light")],
            ["dark", tr("Dark")],
        ]));
        const sync = () => {
            bar.sensitive = settings.get_string("location") === "top-bar";
        };
        settings.connect("changed::location", sync);
        sync();
        page.add(bar);
        window.add(page);
    }
}
