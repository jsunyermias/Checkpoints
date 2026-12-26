// SPDX-License-Identifier: GPL-3.0-or-later
// The questions asked before doing something.

import Clutter from "gi://Clutter";
import GObject from "gi://GObject";

import * as Dialog from "resource:///org/gnome/shell/ui/dialog.js";
import * as ModalDialog from "resource:///org/gnome/shell/ui/modalDialog.js";
import {gettext as tr} from "resource:///org/gnome/shell/extensions/extension.js";

/** The dialogs of the shell have no mnemonics: “_Cancel”, “取消(_C)”. */
function plain(label) {
    return label.replace(/\s*\(_.\)/, "").replace("_", "");
}

const Question = GObject.registerClass(
class CheckpointsQuestion extends ModalDialog.ModalDialog {
    _init({title, description, accept, destructive = false, form = null, action}) {
        super._init({destroyOnClose: true});
        const content = new Dialog.MessageDialogContent({title, description});
        this.contentLayout.add_child(content);
        this.addButton({label: plain(tr("_Cancel")), action: () => this.close(), key: Clutter.KEY_Escape, default: destructive});
        const button = this.addButton({label: plain(accept), action: () => this._accept(action), default: !destructive});
        button.add_style_class_name(destructive ? "checkpoints-destructive" : "checkpoints-suggested");
        if (form) {
            this._form = form;
            content.add_child(form.actor);
            // What is offered is enough to create it: Enter or space
            this.setInitialKeyFocus(button);
            form.onAccept = () => form.ready && this._accept(action);
            form.onChange = () => {
                button.reactive = button.can_focus = form.ready;
                button.opacity = form.ready ? 255 : 120;
            };
        }
    }

    _accept(action) {
        if (this._accepted)
            return;
        this._accepted = true;
        const values = this._form?.values();
        this.close();
        action(values);
    }
});

let open = null;

/** One at a time. `action` gets the values of the `form`, if there is one (see create.js). */
export function ask(options) {
    closeAll();
    const dialog = new Question(options);
    open = dialog;
    dialog.connect("destroy", () => {
        if (open === dialog)
            open = null;
    });
    dialog.open();
}

export function closeAll() {
    open?.destroy();
    open = null;
}
