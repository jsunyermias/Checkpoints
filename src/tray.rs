//! The icon of the system tray, for the desktops that have one (KDE Plasma, XFCE, LXDE…), and the
//! panel it opens: the same as that of the extension for GNOME Shell (see extension/).
//! It is `snapper-gtk --tray`, which starts with the session if the user turns it on.
use super::*;
use crate::i18n::tr;
use std::path::PathBuf;

#[path = "tray_icon.rs"]
mod icon;

const SHOWN: usize = 5;
const MORE: usize = 50;
const WIDTH: i32 = 400;

/// GNOME Shell has no tray: the extension is for it.
fn has_tray(desktop: &str) -> bool {
    !desktop.split(':').any(|name| name.eq_ignore_ascii_case("GNOME"))
}

pub fn offered() -> bool {
    has_tray(&std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default())
}

pub fn app_id() -> String {
    format!("{}.Tray{}", crate::APP_ID, if crate::preview() { ".Devel" } else { "" })
}

/// What starts it with the session. Without it, it ends.
fn autostart() -> PathBuf {
    glib::user_config_dir().join("autostart").join(format!("{}.desktop", app_id()))
}

pub fn is_enabled() -> bool {
    autostart().exists()
}

/// A program in the `Exec` of a launcher.
fn quoted(program: &str) -> String {
    let mut text = String::from("\"");
    for c in program.chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            text.push('\\');
        }
        text.push(c);
        if c == '%' {
            text.push(c);
        }
    }
    text.push('"');
    text.replace('\\', "\\\\") // and, as any other text of the file
}

pub fn set_enabled(on: bool) -> std::io::Result<()> {
    let path = autostart();
    if !on {
        return std::fs::remove_file(path).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) });
    }
    let program = crate::program()?;
    let launcher = format!(
        "[Desktop Entry]\nType=Application\nName={}\nIcon={}\nExec={} --tray\nTerminal=false\nNoDisplay=true\nNotShowIn=GNOME;\n",
        crate::app_name(), crate::APP_ID, quoted(&program.to_string_lossy()),
    );
    std::fs::create_dir_all(path.parent().unwrap_or(&path))?;
    std::fs::write(path, launcher)?;
    crate::spawn(&["--tray"]).map(drop).map_err(std::io::Error::other)
}

const CSS: &str = "
window.tray-panel { background: none; }
.tray-box { background-color: @window_bg_color; color: @window_fg_color; }
window.tray-panel.composited .tray-box {
    margin: 12px;
    border-radius: 15px;
    box-shadow: 0 2px 8px rgba(0, 0, 0, .3), 0 0 0 1px alpha(currentColor, .12);
}
.tray-box .tray-head { padding: 10px; }
.tray-box list { background: none; }
.tray-box list > row { padding: 0 6px 0 18px; min-height: 30px; border-radius: 9px; }
.tray-box list > row:dir(rtl) { padding: 0 18px 0 6px; }
.tray-box list button { min-width: 24px; min-height: 24px; padding: 0; }
";

struct Panel {
    app: adw::Application,
    window: gtk::Window,
    scroll: gtk::ScrolledWindow,
    content: gtk::Box,
    open_button: gtk::Button,
    /// Where it was asked for, to be beside it
    at: Cell<(i32, i32)>,
    generation: Cell<u64>,
    watched: Cell<bool>,
    pending: Cell<bool>,
    /// When it was hidden for not being the active window: that click on the icon only closes it
    closed: Cell<i64>,
    /// How many of each configuration
    shown: RefCell<HashMap<String, usize>>,
    /// A question inside the panel
    asking: Cell<bool>,
}

/// What happened when it was asked for.
struct Found {
    config: Config,
    entries: Result<Vec<(Snapshot, Option<Snapshot>)>, zbus::Error>,
}

pub fn run() -> glib::ExitCode {
    let app = adw::Application::builder().application_id(app_id()).build();
    let hold = RefCell::new(None);
    app.connect_startup(move |app| {
        crate::i18n::apply_direction();
        if let Some(display) = gtk::gdk::Display::default() {
            crate::icons::install(&display);
        }
        hold.replace(Some(app.hold()));
        crate::appearance::apply_saved();
        let panel = Panel::new(app);
        PANEL.with(|p| p.replace(Some(panel)));
        icon::start();
        // Turned off in the menu of the application
        let monitor = gio::File::for_path(autostart()).monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE);
        if let Ok(monitor) = monitor {
            let app = app.clone();
            monitor.connect_changed(move |_, _, _, event| if event == gio::FileMonitorEvent::Deleted { app.quit() });
            MONITOR.with(|m| m.replace(Some(monitor)));
        }
    });
    // Another one was started: this one goes on
    app.connect_activate(|_| {});
    app.run_with_args(&[env!("CARGO_PKG_NAME")])
}

thread_local! {
    static PANEL: RefCell<Option<Rc<Panel>>> = const { RefCell::new(None) };
    static MONITOR: RefCell<Option<gio::FileMonitor>> = const { RefCell::new(None) };
}

/// From any thread: the icon was used in that point of the screen.
fn toggle(x: i32, y: i32) {
    glib::MainContext::default().invoke(move || {
        if let Some(panel) = PANEL.with(|p| p.borrow().clone()) {
            panel.toggle(x, y);
        }
    });
}

fn icon_button(icon: &str, name: &str, action: impl Fn() + 'static) -> gtk::Button {
    let button = gtk::Button::builder().icon_name(icon).tooltip_text(name).valign(gtk::Align::Center).css_classes(["flat", "circular"]).build();
    button.connect_clicked(move |_| action());
    button
}

/// Today the time; before, the day.
fn when(ts: i64) -> String {
    let (Ok(date), Ok(now)) = (glib::DateTime::from_unix_local(ts), glib::DateTime::now_local()) else { return String::new() };
    let format = if date.ymd() == now.ymd() { "%H:%M" } else if date.year() == now.year() { "%e %b" } else { "%e %b %Y" };
    date.format(format).map(|t| t.trim().to_string()).unwrap_or_default()
}

/// The cleanups turned on in the settings of a configuration.
fn cleanups(config: &Config) -> Vec<&'static str> {
    [("NUMBER_CLEANUP", "number"), ("TIMELINE_CLEANUP", "timeline"), ("EMPTY_PRE_POST_CLEANUP", "empty-pre-post")]
        .into_iter().filter(|(key, _)| config.attrs.get(*key).is_some_and(|v| v == "yes")).map(|(_, algorithm)| algorithm).collect()
}

/// Where the panel goes: beside the icon, inside the area without bars.
fn beside((x, y): (i32, i32), (width, height): (i32, i32), (left, top, area_w, area_h): (i32, i32, i32, i32)) -> (i32, i32) {
    let fit = |wanted: i32, start: i32, size: i32, room: i32| wanted.min(start + room - size).max(start);
    let down = y < top + area_h / 2;
    (fit(x - width / 2, left, width, area_w), fit(if down { y } else { y - height }, top, height, area_h))
}

impl Panel {
    fn new(app: &adw::Application) -> Rc<Self> {
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.set_margin_start(6);
        content.set_margin_end(6);
        content.set_margin_bottom(8);
        let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true).child(&content).build();
        let open_button = gtk::Button::builder().label(tr("Open Checkpoints")).hexpand(true).css_classes(["pill", "suggested-action"]).build();
        let refresh = gtk::Button::builder().icon_name("view-refresh-symbolic").tooltip_text(tr("Refresh")).valign(gtk::Align::Center).css_classes(["circular"]).build();
        let head = gtk::Box::builder().spacing(8).css_classes(["tray-head"]).build();
        head.append(&refresh);
        head.append(&open_button);
        let all = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["tray-box"]).overflow(gtk::Overflow::Hidden).build();
        all.append(&head);
        all.append(&scroll);
        // The dialogs of libadwaita go inside it
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title(crate::app_name())
            .decorated(false)
            .resizable(false)
            .hide_on_close(true)
            .default_width(WIDTH)
            .content(&all)
            .css_classes(["tray-panel"])
            .build();
        let display = gtk::prelude::WidgetExt::display(&window);
        let provider = gtk::CssProvider::new();
        provider.load_from_string(CSS);
        gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        all.set_width_request(WIDTH);
        let panel = Rc::new(Panel {
            app: app.clone(), window: window.clone().upcast(), scroll, content, open_button, at: Cell::new((0, 0)), generation: Cell::new(0),
            watched: Cell::new(false), pending: Cell::new(false), closed: Cell::new(0), shown: RefCell::default(), asking: Cell::new(false),
        });
        let weak = Rc::downgrade(&panel);
        refresh.connect_clicked(move |_| if let Some(panel) = weak.upgrade() { panel.load() });
        let weak = Rc::downgrade(&panel);
        panel.open_button.connect_clicked(move |_| if let Some(panel) = weak.upgrade() { panel.open_app(&[]) });
        let weak = Rc::downgrade(&panel);
        window.connect_is_active_notify(move |window| {
            let Some(panel) = weak.upgrade().filter(|_| !window.is_active()) else { return };
            // While it asks it stays, as any other dialog
            if !panel.asking.get() {
                panel.closed.set(glib::monotonic_time());
                window.set_visible(false);
            }
        });
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(&panel);
        keys.connect_key_pressed(move |_, key, _, _| match weak.upgrade() {
            Some(panel) if key == gtk::gdk::Key::Escape => {
                panel.window.set_visible(false);
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        window.add_controller(keys);
        panel
    }

    fn toggle(self: &Rc<Self>, x: i32, y: i32) {
        if self.window.is_visible() {
            return self.window.set_visible(false);
        }
        if glib::monotonic_time() - self.closed.get() < 300_000 {
            return;
        }
        self.at.set((x, y));
        self.shown.borrow_mut().clear();
        let display = gtk::prelude::WidgetExt::display(&self.window);
        if display.is_composited() {
            self.window.add_css_class("composited");
        } else {
            self.window.remove_css_class("composited");
        }
        if self.content.first_child().is_none() {
            self.note("…");
        }
        self.load();
    }

    /// Once it has what it shows, as its size depends on it.
    fn present(self: &Rc<Self>) {
        let (x, y) = self.at.get();
        let scale = self.window.scale_factor();
        let area = icon::work_area(x, y);
        let height = area.map_or(700, |a| a.3 / scale);
        self.scroll.set_max_content_height((height / 2).max(200));
        // Beside the icon from the first moment: it is not seen until it is there
        self.window.set_opacity(0.0);
        self.window.present();
        // The desktop may still be putting it where it wants. Where it does not move it is seen
        // soon all the same
        let (panel, mut tries, closed) = (self.clone(), 0, self.closed.get());
        glib::timeout_add_local(std::time::Duration::from_millis(40), move || {
            tries += 1;
            let there = panel.place(scale);
            if there || tries == 20 {
                panel.window.set_opacity(1.0);
            }
            if there || tries == 100 || !panel.window.is_visible() || panel.closed.get() != closed {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }

    /// Whether it already was there, and as what it is.
    fn place(&self, scale: i32) -> bool {
        let ((x, y), size) = (self.at.get(), (self.window.width() * scale, self.window.height() * scale));
        let (Some(area), Some(surface)) = (icon::work_area(x, y), self.window.surface()) else { return false };
        icon::move_to(&surface, beside((x, y), size, area))
    }

    /// Reads it again, now or when it changes its size.
    fn load(self: &Rc<Self>) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        let panel = self.clone();
        glib::spawn_future_local(async move {
            let found = panel.read().await;
            if panel.generation.get() != generation {
                return;
            }
            panel.draw(found);
            if !panel.window.is_visible() {
                panel.present();
            } else if !panel.asking.get() {
                // It grew or shrank
                let panel = panel.clone();
                glib::timeout_add_local_once(std::time::Duration::from_millis(60), move || { panel.place(panel.window.scale_factor()); });
            }
        });
    }

    async fn read(self: &Rc<Self>) -> Result<(Vec<Found>, bool), zbus::Error> {
        let proxy = snapper::connect().await?;
        let mut configs = proxy.list_configs().await?;
        configs.sort_by(|a, b| (a.name != "root", &a.name).cmp(&(b.name != "root", &b.name)));
        let all = configs.len();
        let (hidden, _) = sidebar::load_hidden();
        configs.retain(|c| !hidden.contains(&c.name));
        let all_hidden = all > 0 && configs.is_empty();
        let mut found = Vec::new();
        for config in configs {
            let entries = snapper::list(&proxy, &config.name, &config.subvolume).await.map(group);
            found.push(Found { config, entries });
        }
        if !self.watched.replace(true) {
            self.watch(proxy);
        }
        Ok((found, all_hidden))
    }

    /// Reads it again if something changes while it is open. Listening does not keep snapperd running.
    fn watch(self: &Rc<Self>, proxy: SnapperProxy<'static>) {
        let panel = self.clone();
        glib::spawn_future_local(async move {
            let Ok(mut signals) = proxy.inner().receive_all_signals().await else { return panel.watched.set(false) };
            while signals.next().await.is_some() {
                if !panel.window.is_visible() || panel.pending.replace(true) {
                    continue;
                }
                let panel = panel.clone();
                glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
                    panel.pending.set(false);
                    if panel.window.is_visible() {
                        panel.load();
                    }
                });
            }
            panel.watched.set(false);
        });
    }

    fn note(&self, text: &str) {
        self.content.append(&gtk::Label::builder().label(text).wrap(true).xalign(0.0).margin_start(12).margin_end(12).margin_top(6).margin_bottom(6).build());
    }

    fn draw(self: &Rc<Self>, found: Result<(Vec<Found>, bool), zbus::Error>) {
        while let Some(child) = self.content.first_child() {
            self.content.remove(&child);
        }
        let (found, all_hidden) = match found {
            Ok(found) => found,
            Err(e) => return self.note(&format!("{}\n{}", tr("Could not connect to snapperd"), snapper::describe_error(&e))),
        };
        if found.is_empty() {
            self.note(if all_hidden { tr("All subvolumes are hidden") } else { tr("No configurations") });
        }
        for found in found {
            self.draw_config(Rc::new(found));
        }
    }

    fn draw_config(self: &Rc<Self>, found: Rc<Found>) {
        let config = &found.config;
        let head = gtk::Box::builder().spacing(6).margin_start(8).margin_end(6).margin_top(4).build();
        head.append(&gtk::Label::builder().label(&config.name).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["dim-label", "heading"]).build());
        head.append(&gtk::Separator::builder().hexpand(true).valign(gtk::Align::Center).build());
        self.content.append(&head);
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
        self.content.append(&list);

        let entries = match &found.entries {
            Ok(entries) => entries,
            Err(e) => {
                let text = if snapper::is_permission_error(e) { tr("No permission").to_owned() } else { snapper::describe_error(e) };
                let label = gtk::Label::builder().label(&text).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
                list.append(&gtk::ListBoxRow::builder().child(&label).build());
                let (panel, name) = (Rc::downgrade(self), config.name.clone());
                list.connect_row_activated(move |_, _| if let Some(panel) = panel.upgrade() { panel.open_app(&["--config", &name]) });
                return;
            }
        };
        let (panel, name) = (Rc::downgrade(self), config.name.clone());
        head.append(&icon_button("list-add-symbolic", tr("New snapshot"), move || {
            if let Some(panel) = panel.upgrade() {
                panel.open_app(&["--config", &name, "--action", "new-snapshot"]);
            }
        }));
        let (panel, which) = (Rc::downgrade(self), found.clone());
        let clean = icon_button("user-trash-symbolic", tr("Clean up now"), move || if let Some(panel) = panel.upgrade() { panel.clean(&which.config) });
        clean.set_sensitive(!cleanups(config).is_empty());
        head.append(&clean);

        if entries.is_empty() {
            self.content.remove(&list);
            return self.note(tr("No snapshots"));
        }
        let shown = self.shown.borrow().get(&config.name).copied().unwrap_or(SHOWN);
        for index in 0..entries.len().min(shown) {
            list.append(&self.row(&found, entries, index));
        }
        let rest = entries.len().saturating_sub(shown);
        if rest > 0 {
            let text = crate::trf!("Show {arg0} more", arg0 = rest.min(MORE));
            list.append(&gtk::ListBoxRow::builder().child(&gtk::Label::builder().label(&text).xalign(0.0).css_classes(["dim-label", "caption"]).build()).build());
        }
        let (panel, found) = (Rc::downgrade(self), found.clone());
        list.connect_row_activated(move |_, row| {
            let (Some(panel), Ok(entries)) = (panel.upgrade(), &found.entries) else { return };
            let index = row.index() as usize;
            let name = found.config.name.clone();
            if index < shown {
                if let Some((pre, _)) = entries.get(index) {
                    panel.open_app(&["--config", &name, "--snapshot", &pre.number.to_string()]);
                }
            } else {
                panel.shown.borrow_mut().insert(name, shown + MORE);
                panel.load();
            }
        });
    }

    fn row(self: &Rc<Self>, found: &Rc<Found>, entries: &[(Snapshot, Option<Snapshot>)], index: usize) -> gtk::ListBoxRow {
        let (pre, post) = &entries[index];
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        line.append(&gtk::Label::builder().label(numbers_label(pre, post)).css_classes(["dim-label", "numeric"]).build());
        line.append(&gtk::Label::builder().label(title_of(pre, post)).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build());
        line.append(&gtk::Label::builder().label(when(pre.date)).css_classes(["dim-label", "caption"]).build());
        let of = |f: fn(&Rc<Self>, &Config, &[Snapshot])| {
            let (panel, found, shown) = (Rc::downgrade(self), found.clone(), std::iter::once(pre.clone()).chain(post.clone()).collect::<Vec<_>>());
            move || if let Some(panel) = panel.upgrade() { f(&panel, &found.config, &shown) }
        };
        line.append(&icon_button("folder-symbolic", tr("Explore in Files"), of(Self::explore)));
        line.append(&icon_button("window-close-symbolic", tr("Delete snapshot…").trim_end_matches('…'), of(Self::delete)));
        gtk::ListBoxRow::builder().child(&line).build()
    }

    fn open_app(&self, options: &[&str]) {
        self.window.set_visible(false);
        if let Err(e) = crate::spawn(options) {
            self.say(&e.to_string());
        }
    }

    fn say(&self, text: &str) {
        let notification = gio::Notification::new(crate::app_name());
        notification.set_body(Some(text));
        notification.set_icon(&gio::ThemedIcon::new(crate::APP_ID));
        self.app.send_notification(None, &notification);
    }

    /// Of a pair, the later one, as in the application.
    fn explore(self: &Rc<Self>, config: &Config, shown: &[Snapshot]) {
        self.window.set_visible(false);
        let (panel, config, shown) = (self.clone(), config.clone(), shown.to_vec());
        glib::spawn_future_local(async move {
            let Some(number) = shown.last().map(|s| s.number) else { return };
            let open = async {
                let proxy = snapper::connect().await?;
                let shown = snapper::Shown::new(&config.subvolume, config.is_lvm(), shown);
                snapper::mount(&proxy, &config.name, &shown, number, true).await
            };
            let failed = match open.await {
                Ok(folder) => {
                    let context = gio::AppLaunchContext::new();
                    crate::restore_backend(|name, value| match value {
                        Some(value) => context.setenv(name, value),
                        None => context.unsetenv(name),
                    });
                    gio::AppInfo::launch_default_for_uri(&gio::File::for_path(folder).uri(), Some(&context)).err().map(|e| e.to_string())
                }
                Err(e) => Some(snapper::describe_error(&e)),
            };
            if let Some(e) = failed {
                panel.say(&e);
            }
        });
    }

    /// Asks in the panel, and then says how it went.
    fn ask(self: &Rc<Self>, title: &str, text: &str, accept: &str, work: impl std::future::Future<Output = Result<String, String>> + 'static) {
        let dialog = adw::AlertDialog::new(Some(title), Some(text));
        dialog.add_responses(&[("cancel", tr("_Cancel")), ("accept", accept)]);
        dialog.set_response_appearance("accept", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let panel = self.clone();
        panel.asking.set(true);
        glib::spawn_future_local(async move {
            let answer = dialog.choose_future(Some(&panel.window)).await;
            panel.asking.set(false);
            if answer == "accept" {
                let result = work.await;
                panel.say(&result.unwrap_or_else(|e| e));
                if panel.window.is_visible() {
                    panel.load();
                }
            }
            if !panel.window.is_active() {
                panel.window.set_visible(false);
            }
        });
    }

    fn delete(self: &Rc<Self>, config: &Config, shown: &[Snapshot]) {
        let label = numbers_label(&shown[0], &shown.get(1).cloned());
        let text = format!("{}\n{}", crate::trf!("{label} will be permanently deleted.", label = label), config.name);
        let (name, shown) = (config.name.clone(), shown.to_vec());
        self.ask(tr("Delete snapshot?"), &text, tr("_Delete"), async move { delete_shown(&name, &shown).await });
    }

    fn clean(self: &Rc<Self>, config: &Config) {
        let algorithms = cleanups(config);
        let what: Vec<&str> = algorithms.iter().map(|a| cleanup_subject(a)).collect();
        let text = crate::trf!("In configuration “{cfg}”, {what} will be deleted according to its settings. This is the same as Snapper's automatic cleanup. This cannot be undone.", cfg = config.name, what = what.join("; "));
        let config = config.clone();
        self.ask(tr("Clean up now?"), &text, tr("_Clean up"), async move {
            let numbers = || async {
                let list = snapper::connect().await?.list_snapshots(&config.name).await?;
                Ok::<_, zbus::Error>(list.iter().map(|s| s.number).collect::<std::collections::HashSet<_>>())
            };
            let before = numbers().await.map_err(|e| snapper::describe_error(&e))?;
            for algorithm in algorithms {
                let cleanup = snapper::Cleanup { algorithm: algorithm.into(), ..Default::default() };
                snapper::cleanup_now(&config.name, &config.subvolume, &cleanup, false).await?;
            }
            let n = before.difference(&numbers().await.map_err(|e| snapper::describe_error(&e))?).count();
            Ok(if n == 0 { tr("There was nothing to delete").to_owned() } else { crate::trnf!("{n} snapshot deleted", "{n} snapshots deleted", n, n = n) })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_there_is_a_tray() {
        assert!(has_tray("KDE") && has_tray("XFCE") && has_tray("LXDE") && has_tray(""));
        assert!(!has_tray("GNOME") && !has_tray("ubuntu:GNOME"));
    }

    #[test]
    fn beside_the_icon_and_inside_the_screen() {
        let area = (0, 0, 1280, 770); // a bar of 30 below
        assert_eq!(beside((1200, 785), (400, 500), area), (880, 270));
        assert_eq!(beside((600, 785), (400, 500), area), (400, 270));
        let area = (1280, 30, 1000, 770); // in the second screen, with the bar above
        assert_eq!(beside((1290, 10), (400, 500), area), (1280, 30));
        // It does not fit: its start is seen
        assert_eq!(beside((1290, 790), (400, 900), area), (1280, 30));
    }

    #[test]
    fn programs_with_strange_names() {
        assert_eq!(quoted("/usr/bin/snapper-gtk"), "\"/usr/bin/snapper-gtk\"");
        assert_eq!(quoted("/a b/100%"), "\"/a b/100%%\"");
        // As glib reads it back
        for name in ["/a b/$x", "/a\"b", "/a\\b", "/a`b"] {
            let file = std::env::temp_dir().join(format!("checkpoints-quoted-{}.desktop", std::process::id()));
            std::fs::write(&file, format!("[Desktop Entry]\nExec={}\n", quoted(name))).unwrap();
            let keys = glib::KeyFile::new();
            keys.load_from_file(&file, glib::KeyFileFlags::NONE).unwrap();
            let exec = keys.string("Desktop Entry", "Exec").unwrap();
            assert_eq!(glib::shell_parse_argv(&exec).unwrap(), [std::ffi::OsString::from(name)]);
            std::fs::remove_file(file).unwrap();
        }
    }
}
