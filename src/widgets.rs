//! Pieces that several windows use: rows, menus and keys.

use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::changelog::changes_text;
use crate::changes;
use crate::i18n::tr;
use crate::snapper;

// When the panel collapses there are two navigation stacks. Each header
// goes back to its own level without relying on the inherited action.
pub(crate) fn back_button(header: &adw::HeaderBar, back: impl Fn() + 'static) -> gtk::Button {
    header.set_show_back_button(false);
    let button = gtk::Button::builder()
        .icon_name("go-previous-symbolic")
        .tooltip_text(crate::i18n::tr("Back"))
        .build();
    button.connect_clicked(move |_| back());
    header.pack_start(&button);
    button
}

/// Context menu on right click, long press on touch screens or the Menu key.
/// Menu actions are looked up from `widget` upwards. `build` makes the menu
/// each time it opens, for what is selected then; if it is empty nothing opens.
pub(crate) fn attach_context_menu(widget: &impl IsA<gtk::Widget>, build: impl Fn() -> gio::Menu + 'static) {
    let show = {
        let widget = widget.clone().upcast::<gtk::Widget>().downgrade();
        let build = Rc::new(build);
        move |x: f64, y: f64| {
            let Some(widget) = widget.upgrade() else { return };
            let menu = build();
            if menu.n_items() == 0 {
                return;
            }
            let popover = crate::menu::popover(&menu);
            popover.set_parent(&widget);
            popover.set_has_arrow(false);
            popover.set_halign(gtk::Align::Start);
            popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
            popover.connect_closed(|p| {
                let p = p.clone();
                glib::idle_add_local_once(move || p.unparent());
            });
            popover.popup();
        }
    };
    let click = gtk::GestureClick::builder().button(gtk::gdk::BUTTON_SECONDARY).build();
    {
        let show = show.clone();
        click.connect_pressed(move |g, _, x, y| {
            g.set_state(gtk::EventSequenceState::Claimed);
            show(x, y);
        });
    }
    widget.add_controller(click);
    let long = gtk::GestureLongPress::builder().touch_only(true).build();
    {
        let show = show.clone();
        long.connect_pressed(move |g, x, y| {
            g.set_state(gtk::EventSequenceState::Claimed);
            show(x, y);
        });
    }
    widget.add_controller(long);
    let group = gio::SimpleActionGroup::new();
    let open = gio::SimpleAction::new("open", None);
    let weak = widget.clone().upcast::<gtk::Widget>().downgrade();
    open.connect_activate(move |_, _| {
        if let Some(w) = weak.upgrade() {
            show(24.0, f64::from(w.height().min(48)) / 2.0);
        }
    });
    group.add_action(&open);
    widget.insert_action_group("context", Some(&group));
}

/// Activates `action` for the row that has the keyboard focus. In a list view
/// the focus is on GTK's own row, which contains the widget with the actions.
pub(crate) fn activate_on_focus(window: &impl IsA<gtk::Root>, action: &str) -> bool {
    let Some(focus) = window.as_ref().focus() else { return false };
    // From the inside out: a row before the list that contains it
    focus.first_child().is_some_and(|child| child.activate_action(action, None).is_ok())
        || focus.activate_action(action, None).is_ok()
}

/// Keys for the whole of a page. GTK's lists have their own Ctrl+A, so these go
/// first, except while typing in a text field.
pub(crate) fn page_keys(
    handle: impl Fn(gtk::gdk::Key, gtk::gdk::ModifierType) -> bool + 'static,
) -> gtk::EventControllerKey {
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |keys, key, _, mods| {
        let typing = keys.widget().and_then(|w| w.root()).and_then(|r| r.focus()).is_some_and(|w| w.is::<gtk::Text>());
        if !typing && handle(key, mods) { glib::Propagation::Stop } else { glib::Propagation::Proceed }
    });
    keys
}

/// The Menu key (or Shift+F10) opens the context menu of the focused row.
pub(crate) fn context_menu_keys() -> gtk::EventControllerKey {
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(|keys, key, _, mods| {
        let shift = mods.contains(gtk::gdk::ModifierType::SHIFT_MASK);
        if key != gtk::gdk::Key::Menu && !(key == gtk::gdk::Key::F10 && shift) {
            return glib::Propagation::Proceed;
        }
        let root = keys.widget().and_then(|w| w.root());
        if root.is_some_and(|root| activate_on_focus(&root, "context.open")) {
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    keys
}

pub(crate) fn info_row(title: &str, value: &str) -> adw::ActionRow {
    adw::ActionRow::builder()
        .title(title)
        .subtitle(value)
        .use_markup(false)
        .subtitle_selectable(true)
        .css_classes(["property"])
        .build()
}

/// Text row for the user data, in snapper's format
/// (`key=value, key=value`). It is marked red while invalid.
pub(crate) fn userdata_row(initial: &str) -> adw::EntryRow {
    let row = adw::EntryRow::builder()
        .title(crate::i18n::tr("User data (key=value, …)"))
        .text(initial)
        .build();
    row.connect_changed(|r| {
        if snapper::parse_userdata(&r.text()).is_ok() {
            r.remove_css_class("error");
        } else {
            r.add_css_class("error");
        }
    });
    row
}

pub(crate) fn mark_changed(row: &adw::ActionRow) {
    row.add_suffix(
        &gtk::Label::builder()
            .label(crate::i18n::tr("Changed"))
            .valign(gtk::Align::Center)
            .css_classes(["caption-heading", "warning"])
            .build(),
    );
}

/// Box with the changes that a restore will undo, for its confirmation.
pub(crate) async fn changes_box(tree: Arc<changes::Tree>, paths: Option<Vec<String>>) -> gtk::ScrolledWindow {
    let text = gio::spawn_blocking(move || changes_text(&tree, paths.as_deref())).await.unwrap_or_default();
    let view = gtk::TextView::builder()
        .editable(false)
        .cursor_visible(false)
        .accepts_tab(false)
        .justification(gtk::Justification::Left)
        .top_margin(9)
        .bottom_margin(9)
        .left_margin(12)
        .right_margin(12)
        .build();
    view.update_property(&[gtk::accessible::Property::Label(tr("Changelog"))]);
    view.buffer().set_text(&text);
    gtk::ScrolledWindow::builder()
        .child(&view)
        .min_content_height(72)
        .max_content_height(240)
        .propagate_natural_height(true)
        .css_classes(["card"])
        .overflow(gtk::Overflow::Hidden)
        .build()
}
