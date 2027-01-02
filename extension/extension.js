// SPDX-License-Identifier: GPL-3.0-or-later
// The snapshots of Checkpoints in the top bar. The look follows Wisp
// (https://github.com/epogonii/wisp); what it does and says is that of Checkpoints.

import Clutter from "gi://Clutter";
import Gio from "gi://Gio";
import GLib from "gi://GLib";
import GObject from "gi://GObject";
import Pango from "gi://Pango";
import Shell from "gi://Shell";
import St from "gi://St";

import {Extension, gettext as tr, ngettext as trn} from "resource:///org/gnome/shell/extensions/extension.js";
import {ensureActorVisibleInScrollView} from "resource:///org/gnome/shell/misc/animationUtils.js";
import {formatTimeSpan} from "resource:///org/gnome/shell/misc/dateUtils.js";
import * as Main from "resource:///org/gnome/shell/ui/main.js";
import * as PanelMenu from "resource:///org/gnome/shell/ui/panelMenu.js";
import * as PopupMenu from "resource:///org/gnome/shell/ui/popupMenu.js";
import * as QuickSettings from "resource:///org/gnome/shell/ui/quickSettings.js";

import {COMMAND, CreateForm} from "./create.js";
import {ask, closeAll} from "./dialogs.js";
import {Snapper, cleanups, denied, describe, entries, hiddenFile, unknownMethod} from "./snapper.js";

const APP = "io.github.jsunyermias.Checkpoints.desktop";
// Snapshots of each subvolume at first, and how many more each time
const SHOWN = 5;
const MORE = 50;
// Milliseconds: what answers to the pointer, and what moves others
const QUICK = 120;
const SLOW = 200;

/** Fills in the {placeholders} of the messages, which are shared with the application. */
function fill(text, values) {
    return text.replace(/\{(\w+)\}/g, (all, name) => values[name] ?? all);
}

function failed(error) {
    if (error.matches?.(Gio.IOErrorEnum, Gio.IOErrorEnum.CANCELLED))
        return;
    Main.notifyError(tr("Checkpoints"), denied(error) ? tr("No permission") : describe(error));
}

/** Opens the application, in a snapshot if the installed version can. */
/** The extension needs the application, which is installed separately. */
function findApp() {
    return Shell.AppSystem.get_default().lookup_app(APP);
}

function openApp(config = null, number = 0) {
    const app = findApp();
    if (!app) {
        Main.notifyError(tr("Checkpoints"), tr("Not installed"));
        return;
    }
    if (!config || !app.app_info.get_boolean("X-Checkpoints-Options")) {
        app.activate();
        return;
    }
    const command = app.app_info.get_commandline().replace(/ ?%[a-zA-Z]/g, "");
    const name = GLib.shell_quote(config).replaceAll("%", "%%");
    try {
        Gio.AppInfo.create_from_commandline(`${command} --config=${name} --snapshot=${number}`,
            app.get_name(), Gio.AppInfoCreateFlags.SUPPORTS_STARTUP_NOTIFICATION)
            .launch([], global.create_app_launch_context(0, -1));
    } catch (error) {
        failed(error);
    }
}

function iconButton(icon, name, action, style = "") {
    const button = new St.Button({
        style_class: `checkpoints-button ${style}`,
        child: new St.Icon({icon_name: icon}),
        accessible_name: name,
        can_focus: true,
        y_align: Clutter.ActorAlign.CENTER,
    });
    button.connect("clicked", action);
    return button;
}

function changed() {
    return new Error(tr("Something has changed since you were asked, so nothing has been done. Try again."));
}

/** What was not there opens its place and fades in. It follows the setting that turns animations off. */
function appear(item) {
    const [, height] = item.get_preferred_height(-1);
    item.set({opacity: 0, height: 0});
    item.ease({
        opacity: 255, height, duration: SLOW, mode: Clutter.AnimationMode.EASE_OUT_QUAD,
        onComplete: () => item.set_height(-1), // its own again
    });
}

/** The name of a subvolume, with its buttons at the end of the line. */
const Header = GObject.registerClass(
class CheckpointsHeader extends PopupMenu.PopupSeparatorMenuItem {
    _init(name, buttons) {
        super._init(name);
        this.add_style_class_name("checkpoints-header");
        this.label.clutter_text.ellipsize = Pango.EllipsizeMode.END;
        for (const button of buttons)
            this.add_child(button);
    }
});

const SnapshotItem = GObject.registerClass(
class CheckpointsSnapshotItem extends PopupMenu.PopupBaseMenuItem {
    _init(entry, {open, explore, remove}) {
        super._init({style_class: "checkpoints-snapshot"});
        this._open = open;
        const label = (text, style, options = {}) => {
            const actor = new St.Label({text, style_class: style, y_align: Clutter.ActorAlign.CENTER, ...options});
            this.add_child(actor);
            return actor;
        };
        // Dimmed with the opacity: it goes with the light and the dark style
        label(entry.label, "checkpoints-number", {opacity: 150});
        const description = label(entry.description || tr("No description"), "", {x_expand: true});
        description.clutter_text.ellipsize = Pango.EllipsizeMode.END;
        label(formatTimeSpan(GLib.DateTime.new_from_unix_local(entry.date)), "checkpoints-age", {opacity: 150});
        this._buttons = [
            iconButton("folder-symbolic", tr("Explore in Files"), explore),
            iconButton("window-close-symbolic", plainLabel(tr("Delete snapshot…")), remove, "checkpoints-delete"),
        ];
        for (const button of this._buttons)
            this.add_child(button);
        [this._explore, this._remove] = this._buttons;
        this.label_actor = description;
        // Deleting, only in the row in use. Its space is kept, so that nothing moves
        this._reveal(0);
        this.connect("notify::active", () => this._reveal(QUICK));
    }

    _reveal(duration) {
        const mode = Clutter.AnimationMode.EASE_OUT_QUAD;
        this._explore.ease({opacity: this.active ? 255 : 190, duration, mode});
        this._remove.ease({opacity: this.active ? 255 : 0, duration, mode});
        this._remove.reactive = this.active;
        this._remove.can_focus = this.active;
    }

    activate(event) {
        super.activate(event); // closes the menu
        this._open();
    }
});

function plainLabel(label) {
    return label.replace(/…$/, "");
}

/** A row that changes the list, so the menu stays open. */
const MoreItem = GObject.registerClass(
class CheckpointsMoreItem extends PopupMenu.PopupMenuItem {
    _init(text, action) {
        super._init(text, {style_class: "checkpoints-more"});
        this.label.opacity = 150;
        this._action = action;
        this.connect("destroy", () => {
            if (this._idle)
                GLib.source_remove(this._idle);
            this._idle = 0;
        });
    }

    activate() {
        // The list is made again without this row: once the click has finished with it
        this._idle ||= GLib.idle_add(GLib.PRIORITY_DEFAULT_IDLE, () => {
            this._idle = 0;
            this._action();
            return GLib.SOURCE_REMOVE;
        });
    }
});

/**
 * What the menu has, wherever it is: `fit` is called when it opens, and `close` closes it with
 * everything around it.
 */
class Contents {
    constructor(menu, icon, {fit, close}) {
        this.menu = menu;
        this._icon = icon;
        this._close = close;
        this._generation = 0;
        /** The last thing that was asked for: see _create(). */
        this._question = 0;
        this._pending = 0;
        this._reading = false;
        this._shown = new Map();
        /** The rows of each subvolume the last time they were drawn. */
        this._drawn = new Map();
        this._configs = null; // not read yet
        this._snapper = new Snapper(() => this._changed());

        // What is hidden in Checkpoints while the menu is open
        this._monitor = hiddenFile().monitor_file(Gio.FileMonitorFlags.WATCH_MOVES, null);
        this._monitor.connect("changed", () => this._changed());

        this._list = new PopupMenu.PopupMenuSection();
        this._scroll = new St.ScrollView({
            style_class: "checkpoints-list",
            hscrollbar_policy: St.PolicyType.NEVER,
            vscrollbar_policy: St.PolicyType.AUTOMATIC,
            child: this._list.box,
        });
        // The section is the scrolled view for the menu that contains it
        this._list.actor = this._scroll;
        this._scroll._delegate = this._list;

        const row = new PopupMenu.PopupBaseMenuItem({reactive: false, can_focus: false, style_class: "checkpoints-open-row"});
        const arrow = new St.Icon({icon_name: "view-refresh-symbolic"});
        arrow.set_pivot_point(0.5, 0.5);
        const refresh = new St.Button({
            style_class: "button checkpoints-refresh", child: arrow, accessible_name: tr("Refresh"), can_focus: true,
        });
        refresh.connect("clicked", () => {
            this._load();
            // Reading is so quick that nothing else would tell that it was done: at least a whole turn
            arrow.remove_all_transitions();
            this._turn(arrow);
        });
        row.add_child(refresh);
        const open = new St.Button({
            style_class: "button default checkpoints-open", label: tr("Open Checkpoints"), can_focus: true, x_expand: true,
        });
        open.connect("clicked", () => {
            this._close();
            openApp();
        });
        row.add_child(open);
        this._openButton = open;
        this.menu.addMenuItem(row);
        // Without a separator: the name of each subvolume already has its line
        this.menu.addMenuItem(this._list);
        this._draw();

        // Nothing is asked to snapperd, which stops when idle, until the menu opens
        this.menu.connect("open-state-changed", (_, isOpen) => {
            if (!isOpen)
                return;
            const {width, height} = Main.layoutManager.findMonitorForActor(menu.sourceActor) ?? Main.layoutManager.primaryMonitor;
            const {scaleFactor} = St.ThemeContext.get_for_stage(global.stage);
            fit(this._scroll, width, height, scaleFactor);
            this._question++;
            this._shown.clear();
            this._drawn.clear(); // the menu has its own animation when it opens
            this._draw(); // what it had, until the answer arrives
            this._load();
        });
    }

    /** Turns until it has been read. */
    _turn(arrow) {
        arrow.rotation_angle_z = 0;
        arrow.ease({
            // With the name that the shell looks for: with “_” it says that it is complete when it begins
            "rotation-angle-z": 360, duration: 500, mode: Clutter.AnimationMode.EASE_IN_OUT_QUAD,
            onComplete: () => {
                if (this._reading && St.Settings.get().enable_animations)
                    this._turn(arrow);
            },
        });
    }

    destroy() {
        this._generation++;
        this._question++;
        if (this._pending)
            GLib.source_remove(this._pending);
        this._pending = 0;
        this._monitor.cancel();
        this._snapper.destroy();
    }

    /** Several signals in a row are one reading. */
    _changed() {
        if (!this.menu.isOpen || this._pending)
            return;
        this._pending = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 300, () => {
            this._pending = 0;
            this._load();
            return GLib.SOURCE_REMOVE;
        });
    }

    async _load() {
        const generation = ++this._generation;
        this._reading = true;
        let configs = [], problem = null;
        this._missing = !findApp();
        try {
            const all = this._missing ? [] : await this._snapper.configs();
            configs = all.filter(config => !config.hidden);
            this._allHidden = all.length > 0 && configs.length === 0;
            await Promise.all(configs.map(async config => {
                try {
                    config.entries = entries(await this._snapper.snapshots(config.name));
                } catch (error) {
                    config.error = error;
                }
            }));
        } catch (error) {
            problem = error;
        }
        if (generation !== this._generation)
            return;
        this._reading = false;
        this._configs = configs;
        this._problem = problem;
        this._draw();
    }

    _draw() {
        // The menu remembers the active row, and would use it once destroyed
        for (const item of this._list._getMenuItems())
            item.active = false;
        this._list.removeAll();
        this._openButton.visible = !this._missing;
        if (this._missing)
            this._note(`${tr("Checkpoints")}\n${tr("Not installed")}`);
        else if (this._problem)
            this._note(`${tr("Could not connect to snapperd")}\n${describe(this._problem)}`);
        else if (this._configs === null)
            this._note("…");
        else if (this._configs.length === 0)
            this._note(this._allHidden ? tr("All subvolumes are hidden") : tr("No configurations"));
        for (const config of this._configs ?? [])
            this._drawConfig(config);
        for (const item of this._list.box.get_children()) {
            item.connect("key-focus-in", () => {
                if (!item.hover)
                    ensureActorVisibleInScrollView(this._scroll, item);
            });
        }
    }

    _note(text) {
        const item = new PopupMenu.PopupMenuItem(text, {reactive: false, can_focus: false});
        item.label.x_expand = true;
        item.label.clutter_text.set({line_wrap: true, ellipsize: Pango.EllipsizeMode.NONE});
        this._list.addMenuItem(item);
    }

    _drawConfig(config) {
        const {name, entries, error} = config;
        if (error) {
            this._list.addMenuItem(new Header(name, []));
            const item = new PopupMenu.PopupImageMenuItem(
                denied(error) ? tr("No permission") : describe(error), "changes-prevent-symbolic", {style_class: "checkpoints-snapshot"});
            item.connect("activate", () => {
                this._close();
                openApp(name);
            });
            this._list.addMenuItem(item);
            return;
        }
        const algorithms = cleanups(config.attrs);
        const clean = iconButton("user-trash-full-symbolic", tr("Clean up now"), () => this._clean(config, algorithms));
        if (algorithms.length === 0) {
            clean.reactive = clean.can_focus = false;
            clean.opacity = 80;
        }
        this._list.addMenuItem(new Header(name, [
            iconButton("list-add-symbolic", tr("New snapshot"), () => this._create(config)),
            clean,
        ]));
        if (entries.length === 0)
            this._note(tr("No snapshots"));
        const shown = this._shown.get(name) ?? SHOWN;
        const before = this._drawn.get(name);
        const key = entry => entry.shown.map(({number, date}) => `${number} ${date}`).join();
        this._drawn.set(name, new Set(entries.slice(0, shown).map(key)));
        for (const entry of entries.slice(0, shown)) {
            const item = new SnapshotItem(entry, {
                open: () => {
                    this._close();
                    openApp(name, entry.number);
                },
                explore: () => this._explore(config, entry),
                remove: () => this._delete(config, entry),
            });
            this._list.addMenuItem(item);
            if (before && !before.has(key(entry)))
                appear(item);
        }
        const rest = entries.length - shown;
        if (rest > 0) {
            this._list.addMenuItem(new MoreItem(fill(tr("Show {arg0} more"), {arg0: Math.min(rest, MORE)}), () => {
                this._shown.set(name, shown + MORE);
                this._draw();
            }));
        }
    }

    /** Asks (without the menu, which would keep the pointer) and then says how it went. */
    _ask(options, work) {
        this._close();
        this._question++;
        ask({
            ...options,
            action: async values => {
                try {
                    Main.osdWindowManager.show(-1, this._icon, await work(values), null, null);
                } catch (error) {
                    failed(error);
                }
            },
        });
    }

    async _create({name, subvolume, attrs}) {
        this._close();
        // Whatever is done meanwhile goes first: this one is forgotten
        const question = ++this._question;
        let snapshots;
        try {
            snapshots = await this._snapper.snapshots(name);
        } catch (error) {
            if (question === this._question)
                failed(error);
            return;
        }
        if (question !== this._question)
            return;
        const form = new CreateForm(snapshots, (attrs.FSTYPE ?? "btrfs") === "btrfs");
        this._ask({title: tr("New snapshot"), description: name, form, accept: tr("_Create")}, async values => {
            if (values.kind === COMMAND) {
                const errors = await this._snapper.createAround(name, subvolume, values);
                if (errors === null)
                    throw changed();
                // Snapper does not say if the command failed
                if (errors)
                    Main.notify(values.command, errors);
                return values.command;
            }
            try {
                const n = await this._snapper.create(name, subvolume, snapshots, values);
                if (n === null)
                    throw changed();
                return fill(tr("Snapshot #{n} created"), {n});
            } catch (error) {
                if (unknownMethod(error))
                    throw new Error(tr("This version of snapper does not support creating writable snapshots"));
                throw error;
            }
        });
    }

    _delete({name, subvolume}, entry) {
        this._ask({
            title: tr("Delete snapshot?"),
            description: [
                fill(tr("{label} will be permanently deleted."), {label: entry.label}),
                [name, entry.description].filter(Boolean).join(" · "),
            ].join("\n"),
            accept: tr("_Delete"), destructive: true,
        }, async () => {
            const result = await this._snapper.delete(name, subvolume, entry.shown);
            if (!result)
                throw changed();
            const {left, failure} = result;
            const n = entry.shown.length - left.length;
            if (left.length === 0)
                return fill(trn("{n} snapshot deleted", "{n} snapshots deleted", n), {n});
            const partly = fill(tr("Deleted {deleted} of {arg0}; snapper did not delete {arg1} (they may be in use or protected)"),
                {deleted: n, arg0: entry.shown.length, arg1: left.map(number => `#${number}`).join(", ")});
            if (failure)
                throw new Error(`${partly}: ${describe(failure)}`);
            return partly;
        });
    }

    _clean({name, subvolume}, algorithms) {
        const what = {
            "number": tr("snapshots with “By number” cleanup that exceed the number limits"),
            "timeline": tr("timeline snapshots that exceed the hourly, daily, monthly and yearly limits"),
            "empty-pre-post": tr("pre/post pairs with “If unchanged” cleanup that have no changes"),
        };
        this._ask({
            title: tr("Clean up now?"),
            description: fill(tr("In configuration “{cfg}”, {what} will be deleted according to its settings. This is the same as Snapper's automatic cleanup. This cannot be undone."),
                {cfg: name, what: algorithms.map(algorithm => what[algorithm]).join("; ")}),
            accept: tr("_Clean up"), destructive: true,
        }, async () => {
            const n = await this._snapper.clean(name, subvolume, algorithms);
            if (n === null)
                throw changed();
            return n ? fill(trn("{n} snapshot deleted", "{n} snapshots deleted", n), {n}) : tr("There was nothing to delete");
        });
    }

    async _explore({name, subvolume}, entry) {
        this._close();
        try {
            // Of a pair, the later one, as in Checkpoints
            const snapshot = entry.shown.at(-1);
            const folder = await this._snapper.folder(name, subvolume, snapshot);
            if (folder === undefined)
                throw changed();
            if (!folder) {
                return Main.notifyError(tr("Checkpoints"),
                    fill(tr("Could not check that what is mounted is snapshot #{n}, so it is not used."), {n: snapshot.number}));
            }
            // Whatever opens folders, not what is chosen for this path
            Gio.AppInfo.launch_default_for_uri(folder.get_uri(), global.create_app_launch_context(0, -1));
        } catch (error) {
            failed(error);
        }
    }
}

const PanelButton = GObject.registerClass(
class CheckpointsPanelButton extends PanelMenu.Button {
    _init(icon, settings) {
        super._init(0.5, tr("Checkpoints"));
        this.add_style_class_name("checkpoints-indicator");
        this.add_child(new St.Icon({gicon: icon, style_class: "system-status-icon"}));
        const {menu} = this;
        this._contents = new Contents(menu, icon, {
            fit: (scroll, width, height, scaleFactor) => {
                // Up to half of the screen: the list scrolls. The panel has just set its own limit
                menu.actor.style = `max-height: ${Math.floor(height / 2 / scaleFactor)}px;`;
                // From border to border. The descriptions take what the rest leaves
                menu.box.width = Math.min(settings.get_int("width") * scaleFactor, width);
                const appearance = settings.get_string("appearance");
                for (const style of ["light", "dark"])
                    menu.actor[style === appearance ? "add_style_class_name" : "remove_style_class_name"](`checkpoints-${style}`);
            },
            close: () => menu.close(),
        });
    }

    /** As wide as the bar is high: a circle. */
    vfunc_get_preferred_width(forHeight) {
        // That of the theme: asking for the actual one would ask for this width again
        const height = forHeight > 0 ? forHeight : Main.panel.get_theme_node().get_height();
        return height > 0 ? [height, height] : super.vfunc_get_preferred_width(forHeight);
    }

    destroy() {
        this._contents.destroy();
        super.destroy();
    }
});

/** One of the quick settings, without an icon in the bar: there is nothing for it to tell. */
const QuickIndicator = GObject.registerClass(
class CheckpointsQuickIndicator extends QuickSettings.SystemIndicator {
    _init(icon) {
        super._init();
        const toggle = new QuickSettings.QuickMenuToggle({title: tr("Checkpoints"), gicon: icon});
        const {menu} = toggle;
        // There is nothing to turn on or off
        toggle.connect("clicked", () => menu.open());
        menu.setHeader(icon, tr("Checkpoints"));
        this._contents = new Contents(menu, icon, {
            // The rest of the quick settings is above
            fit: (scroll, width, height, scaleFactor) => {
                scroll.style = `max-height: ${Math.floor(height / 3 / scaleFactor)}px;`;
            },
            close: () => Main.panel.closeQuickSettings(),
        });
        this.quickSettingsItems.push(toggle);
    }

    destroy() {
        this._contents.destroy();
        for (const item of this.quickSettingsItems) {
            item.menu.destroy(); // it is not inside the item
            item.destroy();
        }
        super.destroy();
    }
});

export default class CheckpointsExtension extends Extension {
    enable() {
        this._icon = Gio.icon_new_for_string(`${this.path}/icons/checkpoints-symbolic.svg`);
        this._settings = this.getSettings();
        this._settings.connectObject("changed::location", () => this._place(), this);
        this._place();
    }

    /** Where the preferences say (see prefs.js). */
    _place() {
        closeAll();
        this._indicator?.destroy();
        if (this._settings.get_string("location") === "quick-settings") {
            this._indicator = new QuickIndicator(this._icon);
            Main.panel.statusArea.quickSettings.addExternalIndicator(this._indicator);
        } else {
            this._indicator = new PanelButton(this._icon, this._settings);
            Main.panel.addToStatusArea(this.uuid, this._indicator);
        }
    }

    disable() {
        this._settings?.disconnectObject(this);
        this._settings = null;
        closeAll();
        this._indicator?.destroy();
        this._indicator = null;
        this._icon = null;
    }
}
