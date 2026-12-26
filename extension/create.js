// SPDX-License-Identifier: GPL-3.0-or-later
// What can be chosen for a new snapshot: the same as in the dialog of Checkpoints.

import Clutter from "gi://Clutter";
import GObject from "gi://GObject";
import Pango from "gi://Pango";
import Shell from "gi://Shell";
import St from "gi://St";

import {gettext as tr, pgettext as trc} from "resource:///org/gnome/shell/extensions/extension.js";
import {ensureActorVisibleInScrollView} from "resource:///org/gnome/shell/misc/animationUtils.js";
import * as Main from "resource:///org/gnome/shell/ui/main.js";
import * as PopupMenu from "resource:///org/gnome/shell/ui/popupMenu.js";
import * as ShellEntry from "resource:///org/gnome/shell/ui/shellEntry.js";

import {POST, PRE, SINGLE, openPres, parseUserdata} from "./snapper.js";

export const COMMAND = 3;

const VERTICAL = {orientation: Clutter.Orientation.VERTICAL};
const CENTER = {y_align: Clutter.ActorAlign.CENTER};

function titles(title, subtitle = null) {
    const box = new St.BoxLayout({...VERTICAL, ...CENTER, x_expand: true});
    box.add_child(new St.Label({text: title}));
    if (subtitle)
        box.add_child(new St.Label({text: subtitle, style_class: "checkpoints-small", opacity: 150}));
    return box;
}

function rowButton(name, children, action) {
    const row = new St.BoxLayout({style_class: "checkpoints-row", x_expand: true});
    children.forEach(child => row.add_child(child));
    const button = new St.Button({
        style_class: "checkpoints-row-button", child: row, can_focus: true, x_expand: true, accessible_name: name,
    });
    button.connect("clicked", action);
    return button;
}

/** One of several `options`: [value, label]. */
class Choice {
    constructor(title, options, value, onChange = () => {}) {
        this.value = value;
        const label = new St.Label({style_class: "checkpoints-value", opacity: 190, ...CENTER});
        label.clutter_text.ellipsize = Pango.EllipsizeMode.END;
        const show = () => {
            label.text = options.find(([v]) => v === this.value)?.[1] ?? "";
            this.actor.accessible_name = `${title}: ${label.text}`;
        };
        this.actor = rowButton(title, [titles(title), label, new St.Icon({icon_name: "pan-down-symbolic", ...CENTER})],
            () => this._open(options, chosen => {
                this.value = chosen;
                show();
                onChange(chosen);
            }));
        show();
        this.actor.connect("destroy", () => this._menu?.destroy());
    }

    _open(options, choose) {
        this._menu?.destroy();
        const menu = new PopupMenu.PopupMenu(this.actor, 0.9, St.Side.TOP);
        menu.setSourceAlignment(0.9); // under the value
        const section = new PopupMenu.PopupMenuSection();
        const scroll = new St.ScrollView({
            style_class: "checkpoints-choices", hscrollbar_policy: St.PolicyType.NEVER,
            vscrollbar_policy: St.PolicyType.AUTOMATIC, child: section.box,
        });
        section.actor = scroll;
        scroll._delegate = section;
        let current = null;
        for (const [value, text] of options) {
            const item = new PopupMenu.PopupMenuItem(text);
            item.setOrnament(value === this.value ? PopupMenu.Ornament.CHECK : PopupMenu.Ornament.NONE);
            item.connect("activate", () => choose(value));
            item.connect("key-focus-in", () => item.hover || ensureActorVisibleInScrollView(scroll, item));
            if (value === this.value)
                current = item;
            section.addMenuItem(item);
        }
        menu.addMenuItem(section);
        Main.uiGroup.add_child(menu.actor);
        menu.actor.hide();
        // Over a dialog, which has the pointer and the keyboard
        new PopupMenu.PopupMenuManager(this.actor, {actionMode: Shell.ActionMode.SYSTEM_MODAL}).addMenu(menu);
        this._menu = menu;
        menu.connect("destroy", () => {
            if (this._menu === menu)
                this._menu = null;
        });
        menu.open();
        current?.grab_key_focus();
    }
}

class Switch {
    constructor(title, subtitle, state) {
        const toggle = new PopupMenu.Switch(state);
        toggle.y_align = Clutter.ActorAlign.CENTER;
        this._toggle = toggle;
        this.actor = rowButton(title, [titles(title, subtitle), toggle], () => toggle.toggle());
        this.actor.accessible_role = toggle.accessible_role;
    }

    get value() {
        return this._toggle.state;
    }
}

/** The title is inside while it is empty, and above the text afterwards. */
class Text {
    constructor(title, form) {
        this._entry = new St.Entry({hint_text: title, can_focus: true, x_expand: true, accessible_name: title});
        ShellEntry.addContextMenu(this._entry);
        const above = new St.Label({text: title, style_class: "checkpoints-small", opacity: 150, visible: false});
        const box = new St.BoxLayout({...VERTICAL, ...CENTER, x_expand: true});
        box.add_child(above);
        box.add_child(this._entry);
        this.actor = new St.BoxLayout({style_class: "checkpoints-row", x_expand: true});
        this.actor.add_child(box);
        const pencil = new St.Icon({icon_name: "document-edit-symbolic", opacity: 190, ...CENTER});
        this.actor.add_child(pencil);
        this._entry.clutter_text.connect("key-focus-in", () => pencil.hide());
        this._entry.clutter_text.connect("key-focus-out", () => pencil.show());
        this._entry.clutter_text.connect("text-changed", () => {
            above.visible = this._entry.text !== "";
            form.changed();
        });
        this._entry.clutter_text.connect("activate", () => form.onAccept());
    }

    get value() {
        return this._entry.text.trim();
    }
}

export class CreateForm {
    /** `btrfs`: only there can another snapshot be copied. */
    constructor(snapshots, btrfs) {
        this.onChange = () => {};
        this.onAccept = () => {};
        this._btrfs = btrfs;
        const option = s => [s.number, `#${s.number} ${s.description}`.trim()];
        const pres = openPres(snapshots);

        this._kind = new Choice(tr("Type"), [
            [SINGLE, tr("Single")],
            [PRE, trc("snapshot type", "Pre")],
            ...(pres.length ? [[POST, trc("snapshot type", "Post")]] : []),
            [COMMAND, tr("Command")],
        ], SINGLE, () => this.changed());
        this._pre = new Choice(tr("Closes the pair started by"), pres.map(option), pres[0]?.number ?? 0);
        this._command = new Text(tr("Command"), this);
        this._source = new Choice(tr("Copy of"), [[0, tr("Current system")], ...snapshots.toReversed().map(option)], 0);
        this._description = new Text(tr("Description"), this);
        this._cleanup = new Choice(tr("Cleanup"), [
            ["", tr("Keep (no automatic cleanup)")],
            ["number", tr("By number")],
            ["timeline", tr("Timeline (timeline)")],
            ["empty-pre-post", tr("Unchanged pre/post pair")],
        ], "number");
        this._important = new Switch(tr("Important"), tr("Counts towards “Maximum important”"), false);
        this._userdata = new Text(tr("User data (key=value, …)"), this);
        this._readOnly = new Switch(tr("Read-only"), tr("Disable to allow modifications later"), true);

        const card = new St.BoxLayout({...VERTICAL, style_class: "checkpoints-card", x_expand: true});
        for (const field of [this._kind, this._pre, this._command, this._source, this._description,
            this._cleanup, this._important, this._userdata, this._readOnly]) {
            if (field !== this._kind) {
                const line = new St.Widget({style_class: "checkpoints-line", x_expand: true});
                field.actor.bind_property("visible", line, "visible", GObject.BindingFlags.SYNC_CREATE);
                card.add_child(line);
            }
            card.add_child(field.actor);
        }
        this.actor = new St.ScrollView({
            style_class: "checkpoints-form", hscrollbar_policy: St.PolicyType.NEVER,
            vscrollbar_policy: St.PolicyType.AUTOMATIC, child: card, x_expand: true,
        });
        for (const field of card.get_children())
            field.connect("key-focus-in", () => ensureActorVisibleInScrollView(this.actor, field));
        this.changed();
    }

    changed() {
        if (!this.actor)
            return; // still being made
        const kind = this._kind.value;
        this._pre.actor.visible = kind === POST;
        this._command.actor.visible = kind === COMMAND;
        // Pre and post are always read-only in snapper
        this._source.actor.visible = kind === SINGLE && this._btrfs;
        this._readOnly.actor.visible = kind === SINGLE;
        const valid = parseUserdata(this._userdata.value) !== null;
        if (valid)
            this._userdata.actor.remove_style_class_name("checkpoints-row-invalid");
        else
            this._userdata.actor.add_style_class_name("checkpoints-row-invalid");
        this.ready = valid && (kind !== COMMAND || this._command.value !== "");
        this.onChange();
    }

    values() {
        const userdata = parseUserdata(this._userdata.value);
        if (this._important.value)
            userdata.important = "yes";
        return {
            kind: this._kind.value,
            pre: this._pre.value,
            source: this._btrfs ? this._source.value : 0,
            command: this._command.value,
            description: this._description.value,
            cleanup: this._cleanup.value,
            readOnly: this._readOnly.value,
            userdata,
        };
    }
}
