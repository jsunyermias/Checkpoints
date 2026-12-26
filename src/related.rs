//! The other applications of the project (Checkpoints, btrfs Volumes and
//! Checkpoints Cloner), opened from the main menu when they are installed.
//! Each one covers only its own job; this only launches them.
//! In the other two this file names them as their launchers do.
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;

const IDS: [&str; 3] = [
    "io.github.jsunyermias.Checkpoints",
    "io.github.jsunyermias.BtrfsVolumes",
    "io.github.jsunyermias.CheckpointsCloner",
];

/// The installed applications among `IDS`, except `own`, in that order.
fn installed(own: &str) -> Vec<gio::AppInfo> {
    let all = gio::AppInfo::all();
    IDS.iter()
        .filter(|id| **id != own)
        .filter_map(|id| {
            let desktop = format!("{id}.desktop");
            all.iter().find(|a| a.id().is_some_and(|i| i == desktop)).cloned()
        })
        .collect()
}

fn label(id: &str) -> Option<&'static str> {
    match id.strip_suffix(".desktop")? {
        "io.github.jsunyermias.BtrfsVolumes" => Some(crate::i18n::tr("btrfs settings")),
        "io.github.jsunyermias.CheckpointsCloner" => Some(crate::i18n::tr("Cloning settings")),
        _ => None,
    }
}

/// Adds `win.open-related` to `window` and returns the menu section with the
/// other installed applications, named after what they are for here. `None` when none is installed.
pub fn install(window: &impl IsA<gtk::ApplicationWindow>, own: &str) -> Option<gio::Menu> {
    let apps = installed(own);
    if apps.is_empty() {
        return None;
    }
    let action = gio::SimpleAction::new("open-related", Some(glib::VariantTy::STRING));
    let w = window.clone().upcast::<gtk::ApplicationWindow>();
    let display = WidgetExt::display(&w);
    action.connect_activate(move |_, target| {
        let Some(id) = target.and_then(|t| t.get::<String>()) else { return };
        let Some(app) = installed("").into_iter().find(|a| a.id().is_some_and(|i| i == id)) else { return };
        let context = display.app_launch_context();
        if let Err(e) = app.launch(&[], Some(&context)) {
            glib::g_warning!("related", "Could not open {id}: {e}");
        }
    });
    w.add_action(&action);
    let section = gio::Menu::new();
    for app in apps {
        let Some(id) = app.id() else { continue };
        let name = label(&id).map_or_else(|| app.display_name(), Into::into);
        let item = gio::MenuItem::new(Some(&name), None);
        item.set_action_and_target_value(Some("win.open-related"), Some(&id.to_variant()));
        section.append_item(&item);
    }
    Some(section)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_application_is_one_of_them() {
        assert!(super::IDS.contains(&crate::APP_ID));
        for id in super::IDS.iter().filter(|id| **id != crate::APP_ID) {
            assert!(super::label(&format!("{id}.desktop")).is_some());
        }
    }
}
