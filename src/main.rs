mod admin;
mod appearance;
mod browser;
mod breadcrumbs;
mod changes;
mod content;
mod filemap;
mod history;
mod menu;
mod multicompare;
mod ops;
mod i18n;
mod privileged;
mod props;
mod related;
mod selection;
mod settings;
mod snapper;
mod systemd;
mod window;

use adw::prelude::*;
use gtk::glib;

fn app_name() -> &'static str {
    i18n::tr("Checkpoints")
}

const APP_ID: &str = "io.github.jsunyermias.Checkpoints";

/// Where the packages install the administrator helper and the translations.
/// Set when building (`make`); without them, the development layout in /usr/local.
const LIBEXECDIR: &str = match option_env!("LIBEXECDIR") { Some(d) => d, None => "/usr/local/libexec" };
const LOCALEDIR: &str = match option_env!("LOCALEDIR") { Some(d) => d, None => "/usr/local/share/locale" };

/// The administrator helper, run through pkexec.
fn helper_path() -> String {
    // The preview has its own, so as not to touch that of the installed application
    format!("{LIBEXECDIR}/checkpoints-admin{}", if preview() { "-devel" } else { "" })
}

/// `make preview`: it does not mix with the installed application, nor use its helper.
fn preview() -> bool {
    cfg!(debug_assertions) && std::env::var_os("CHECKPOINTS_PREVIEW").is_some()
}

fn main() -> glib::ExitCode {
    i18n::init("snapper-gtk");
    glib::set_application_name(app_name());
    let id = if preview() {
        "io.github.jsunyermias.Checkpoints.Devel"
    } else {
        APP_ID
    };
    let app = adw::Application::builder().application_id(id).build();

    // Built-in GtkWindow action; it emits close-request (and saves the size)
    app.set_accels_for_action("window.close", &["<Control>w", "<Control>q"]);
    app.set_accels_for_action("win.new-snapshot", &["<Control>n"]);
    app.set_accels_for_action("win.refresh", &["F5", "<Control>r"]);
    app.set_accels_for_action("win.config-settings", &["<Control>comma"]);
    app.set_accels_for_action("win.shortcuts", &["<Control>question"]);

    app.connect_startup(|_| {
        i18n::apply_direction();
        if let Some(display) = gtk::gdk::Display::default() {
            multicompare::install_style(&display);
        }
        #[cfg(debug_assertions)]
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::IconTheme::for_display(&display)
                .add_search_path(concat!(env!("CARGO_MANIFEST_DIR"), "/data/icons"));
        }
        gtk::Window::set_default_icon_name(APP_ID);
    });

    app.connect_activate(|app| {
        if let Some(win) = app.active_window() {
            win.present();
            return;
        }
        window::build(app);
    });

    app.run()
}
