//! The language in the interface: its direction and the menu to choose it.

use crate::i18n::{installed, is_rtl, select, selected, tr};

/// GTK takes the text direction from the process locale; the interface follows
/// the language actually shown (English if there is no catalog). Call once GTK
/// is initialized, before building windows.
pub(crate) fn apply_direction() {
    gtk::Widget::set_default_direction(if is_rtl() { gtk::TextDirection::Rtl } else { gtk::TextDirection::Ltr });
}

/// Build the language menu from catalogs actually available in the user's directory.
pub(crate) fn language_menu() -> gtk::gio::Menu {
    use gtk::gio;
    use gtk::glib::variant::ToVariant;
    let menu = gio::Menu::new();
    for lang in installed() {
        let item = gio::MenuItem::new(Some(&lang.name), None);
        item.set_action_and_target_value(Some("win.language"), Some(&lang.id.to_variant()));
        menu.append_item(&item);
    }
    menu
}

/// Install a stateful selection action. Applying on next launch avoids
/// destroying an open window or interrupting filesystem jobs.
pub(crate) fn install_action(window: &adw::ApplicationWindow, toasts: &adw::ToastOverlay) {
    use adw::prelude::*;
    use gtk::{gio, glib};
    let action = gio::SimpleAction::new_stateful(
        "language", Some(glib::VariantTy::STRING), &selected().to_variant());
    let toasts = toasts.clone();
    action.connect_activate(move |action, value| {
        let Some(id) = value.and_then(|v| v.get::<String>()) else { return };
        match select(&id) {
            Ok(()) => {
                action.set_state(&id.to_variant());
                toasts.add_toast(adw::Toast::new(tr("Language saved. Restart the application to apply it.")));
            }
            Err(error) => {
                toasts.add_toast(adw::Toast::new(&crate::trf!(
                    "Could not save language: {error}", error = error)));
            }
        }
    });
    window.add_action(&action);
}
