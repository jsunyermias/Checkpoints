mod appearance;
mod breadcrumbs;
mod companion;
mod content;
mod detail;
mod elsewhere;
mod entry;
mod filemap;
mod history;
mod icons;
mod language;
mod menu;
mod motion;
mod multicompare;
mod ops;
mod props;
mod related;
mod restore;
mod selection;
mod settings;
mod versions;
mod widgets;
mod window;

// Without interface, in core/
pub(crate) use checkpoints_core::{
    admin, attributes, changelog, changes, comparison, copying, demo, edit, folders, i18n, listing, mounting,
    packages, preferences, privileged, snapper, systemd, tally, tray, values,
    app_name, preview, spawn, trf, trnf, APP_ID,
};

use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::Cell;
use std::rc::Rc;

/// What says that the tour was already shown to this user.
fn tour_file() -> std::path::PathBuf {
    glib::user_config_dir().join("snapper-gtk").join("tour")
}

/// The tour the first time and then, in any case, the window.
fn first_time(app: &adw::Application) -> bool {
    let file = tour_file();
    if file.exists() {
        return false;
    }
    let Ok(tour) = spawn(&["--tour"]) else { return false };
    let (app, hold) = (app.clone(), app.hold());
    glib::spawn_future_local(async move {
        let _ = tour.wait_future().await;
        // Seen or skipped. If it cannot be saved, it appears again
        let _ = std::fs::create_dir_all(file.parent().unwrap_or(&file)).and_then(|()| std::fs::write(&file, ""));
        window::build(&app);
        drop(hold);
    });
    true
}

fn main() -> glib::ExitCode {
    i18n::init("snapper-gtk");
    glib::set_application_name(app_name());
    let option = |name: &str| std::env::args_os().nth(1).is_some_and(|a| a == name);
    if option("--tray") {
        return tray::run();
    }
    let tour = option("--tour");
    if tour {
        // Private to the user, as what it is in
        if let Err(e) = demo::start(&glib::user_runtime_dir()).or_else(|_| demo::start(&glib::tmp_dir())) {
            eprintln!("{e}");
            return glib::ExitCode::FAILURE;
        }
    }
    let id = if preview() {
        "io.github.jsunyermias.Checkpoints.Devel"
    } else {
        APP_ID
    };
    let app = adw::Application::builder()
        .application_id(id)
        .flags(if tour { gio::ApplicationFlags::NON_UNIQUE } else { gio::ApplicationFlags::HANDLES_COMMAND_LINE })
        .build();
    // For the GNOME Shell extension (extension/), or for scripts
    app.add_main_option("config", b'c'.into(), glib::OptionFlags::NONE, glib::OptionArg::String,
        "Open this Snapper configuration", Some("NAME"));
    app.add_main_option("snapshot", b's'.into(), glib::OptionFlags::NONE, glib::OptionArg::Int,
        "Open this snapshot of the configuration given with --config", Some("NUMBER"));
    // For the actions of the launcher (data/*.desktop)
    app.add_main_option("action", b'a'.into(), glib::OptionFlags::NONE, glib::OptionArg::String,
        "Open a dialog: new-snapshot, new-config or routines", Some("NAME"));
    app.add_main_option("tour", 0u8.into(), glib::OptionFlags::NONE, glib::OptionArg::None,
        "Show the tour, with example data (it has to be the only option)", None);
    app.add_main_option("tray", 0u8.into(), glib::OptionFlags::NONE, glib::OptionArg::None,
        "Stay in the system tray (it has to be the only option)", None);

    // Built-in GtkWindow action; it emits close-request (and saves the size)
    app.set_accels_for_action("window.close", &["<Control>w", "<Control>q"]);
    app.set_accels_for_action("win.new-snapshot", &["<Control>n"]);
    app.set_accels_for_action("win.refresh", &["F5", "<Control>r"]);
    app.set_accels_for_action("win.config-settings", &["<Control>comma"]);
    app.set_accels_for_action("win.shortcuts", &["<Control>question"]);

    app.connect_startup(|_| {
        language::apply_direction();
        if let Some(display) = gtk::gdk::Display::default() {
            multicompare::install_style(&display);
            icons::install(&display);
        }
        gtk::Window::set_default_icon_name(APP_ID);
    });

    /// Not the active one, which may be that of Compare.
    fn main_window(app: &adw::Application) -> Option<adw::ApplicationWindow> {
        app.windows().into_iter().find_map(|w| w.downcast().ok())
    }

    // It arrives here also when the application was already open
    // Something was asked for: this time without the tour
    let asked = Rc::new(Cell::new(false));
    let asked2 = asked.clone();
    app.connect_command_line(move |app, line| {
        let options = line.options_dict();
        asked2.set(options.contains("config") || options.contains("action"));
        app.activate();
        if let (Some(config), Some(window)) = (options.lookup::<String>("config").ok().flatten(), main_window(app)) {
            let number = options.lookup::<i32>("snapshot").ok().flatten().and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
            ActionGroupExt::activate_action(&window, "open-snapshot", Some(&(config, number).to_variant()));
        }
        if let (Some(name), Some(window)) = (options.lookup::<String>("action").ok().flatten(), main_window(app)) {
            ActionGroupExt::activate_action(&window, "from-launcher", Some(&name.to_variant()));
        }
        glib::ExitCode::SUCCESS
    });

    let waiting = Cell::new(false);
    app.connect_activate(move |app| {
        if let Some(win) = app.active_window() {
            win.present();
            return;
        }
        if tour {
            return window::build(app);
        }
        // The tour is open: the window comes after it
        if waiting.get() && !tour_file().exists() && !asked.get() {
            return;
        }
        waiting.set(!asked.get() && first_time(app));
        if !waiting.get() {
            window::build(app);
        }
    });

    let code = app.run_with_args(&std::env::args().filter(|a| a != "--tour").collect::<Vec<_>>());
    demo::stop();
    code
}
