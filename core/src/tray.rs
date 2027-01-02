//! The panel of the system tray, for the desktops that have one (KDE Plasma, XFCE, LXDE…): the same as
//! that of the extension for GNOME Shell (see extension/). It is `snapper-gtk --tray`, which starts with
//! the session if the user turns it on, and which does everything except being seen: the icon and the
//! panel are another program (see tray/), with Qt for KDE Plasma and with GTK 3 for XFCE and LXDE.
//! What one says to the other are lines of JSON.
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use futures_util::StreamExt;
use gio::prelude::*;

use crate::edit::delete_shown;
use crate::i18n::tr;
use crate::listing::{cleanup_subject, group, numbers_label, title_of};
use crate::snapper::{self, Config, Snapshot, SnapperProxy};
use serde_json::{json, Value};
use std::path::PathBuf;

const SHOWN: usize = 5;
const MORE: usize = 50;
const QT: &str = "checkpoints-tray-qt";
const GTK: &str = "checkpoints-tray-gtk";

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

/// The one that looks like the rest of the desktop. Each one is in the package of its name.
fn program_for(desktop: &str) -> &'static str {
    let qt = desktop.split(':').any(|name| ["KDE", "LXQt"].iter().any(|d| name.eq_ignore_ascii_case(d)));
    if qt { QT } else { GTK }
}

fn suited() -> &'static str {
    program_for(&std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default())
}

/// The program with the icon and the panel. The other one also works, if only that one is installed.
/// Before installing, those of `make tray-qt` and `make tray-gtk`.
fn panel_program() -> Option<PathBuf> {
    let beside = crate::program().ok().and_then(|p| Some(p.parent()?.to_owned()));
    let first = suited();
    [first, if first == QT { GTK } else { QT }].into_iter().find_map(|name| {
        let built = beside.as_ref().map(|folder| folder.join(name.trim_start_matches("checkpoints-")).join(name));
        built.into_iter().chain([PathBuf::from(crate::LIBEXECDIR).join(name)]).find(|p| p.is_file())
    })
}

pub fn is_installed() -> bool {
    panel_program().is_some()
}

fn not_installed() -> String {
    crate::trf!("The package “{name}” is not installed", name = suited())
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
    if !is_installed() {
        return Err(std::io::Error::other(not_installed()));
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

/// What happened when it was asked for.
struct Found {
    config: Config,
    entries: Result<Vec<(Snapshot, Option<Snapshot>)>, zbus::Error>,
}

type Work = std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>>>>;

struct Tray {
    app: gio::Application,
    input: gio::OutputStream,
    found: RefCell<Vec<Rc<Found>>>,
    generation: Cell<u64>,
    open: Cell<bool>,
    watched: Cell<bool>,
    pending: Cell<bool>,
    /// How many of each configuration
    shown: RefCell<HashMap<String, usize>>,
    /// What is done if the question in the panel is accepted
    asked: RefCell<Option<Work>>,
}

pub fn run() -> glib::ExitCode {
    let app = gio::Application::builder().application_id(app_id()).build();
    let (kept, failed) = (RefCell::new(None), Rc::new(Cell::new(false)));
    let failed2 = failed.clone();
    app.connect_startup(move |app| {
        if let Err(e) = Tray::start(app, &failed2) {
            eprintln!("snapper-gtk: {e}");
            failed2.set(true);
            return;
        }
        // Turned off in the menu of the application
        let monitor = gio::File::for_path(autostart()).monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE);
        if let Ok(monitor) = &monitor {
            let app = app.clone();
            monitor.connect_changed(move |_, _, _, event| if event == gio::FileMonitorEvent::Deleted { app.quit() });
        }
        kept.replace(Some((app.hold(), monitor)));
    });
    // Another one was started: this one goes on
    app.connect_activate(|_| {});
    let code = app.run_with_args(&[crate::NAME]);
    if failed.get() { glib::ExitCode::FAILURE } else { code }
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

/// What the panel shows of a configuration.
fn described(found: &Found, shown: usize) -> Value {
    let name = &found.config.name;
    let entries = match &found.entries {
        Ok(entries) => entries,
        Err(e) => {
            let text = if snapper::is_permission_error(e) { tr("No permission").to_owned() } else { snapper::describe_error(e) };
            return json!({ "name": name, "error": text });
        }
    };
    let rows: Vec<Value> = entries.iter().take(shown).map(|(pre, post)| json!({
        "number": pre.number, "label": numbers_label(pre, post), "title": title_of(pre, post), "when": when(pre.date),
    })).collect();
    let rest = entries.len().saturating_sub(shown);
    json!({
        "name": name,
        "clean": !cleanups(&found.config).is_empty(),
        "rows": rows,
        "more": if rest > 0 { crate::trf!("Show {arg0} more", arg0 = rest.min(MORE)) } else { String::new() },
    })
}

impl Tray {
    /// The program of the panel ends when this one does, as it no longer gets anything from it.
    fn start(app: &gio::Application, failed: &Rc<Cell<bool>>) -> Result<(), Box<dyn std::error::Error>> {
        let program = panel_program().ok_or_else(|| std::io::Error::other(not_installed()))?;
        let child = gio::Subprocess::newv(&[program.as_os_str()], gio::SubprocessFlags::STDIN_PIPE | gio::SubprocessFlags::STDOUT_PIPE)?;
        let (Some(input), Some(output)) = (child.stdin_pipe(), child.stdout_pipe()) else { return Err("no pipes".into()) };
        let tray = Rc::new(Tray {
            app: app.clone(), input, found: RefCell::default(), generation: Cell::new(0), open: Cell::new(false),
            watched: Cell::new(false), pending: Cell::new(false), shown: RefCell::default(), asked: RefCell::default(),
        });
        tray.tell(&json!({
            "is": "texts",
            "id": crate::APP_ID,
            "name": crate::app_name(),
            "rtl": crate::i18n::is_rtl(),
            "appearance": crate::preferences::appearance(),
            "open": tr("Open Checkpoints"), "refresh": tr("Refresh"), "new": tr("New snapshot"), "clean": tr("Clean up now"),
            "explore": tr("Explore in Files"), "delete": tr("Delete snapshot…").trim_end_matches('…'),
            "cancel": tr("_Cancel").replace('_', ""), "empty": tr("No snapshots"), "shown": tr("Show in the system tray"),
        }));
        let output = gio::DataInputStream::new(&output);
        let (app, failed) = (app.clone(), failed.clone());
        glib::spawn_future_local(async move {
            while let Ok(Some(line)) = output.read_line_utf8_future(glib::Priority::DEFAULT).await {
                if let Ok(what) = serde_json::from_str(&line) {
                    tray.hear(&what);
                }
            }
            failed.set(child.wait_check_future().await.is_err());
            app.quit();
        });
        Ok(())
    }

    fn tell(&self, what: &Value) {
        // If it ended, this one ends when it notices it
        let _ = self.input.write_all(format!("{what}\n").as_bytes(), gio::Cancellable::NONE);
    }

    fn hear(self: &Rc<Self>, what: &Value) {
        let text = |key: &str| what[key].as_str().unwrap_or_default();
        let found = self.found.borrow().iter().find(|f| f.config.name == text("config")).cloned();
        let entry = found.as_ref().and_then(|found| {
            let (pre, post) = found.entries.as_ref().ok()?.iter().find(|(pre, _)| what["number"] == pre.number)?;
            Some(std::iter::once(pre.clone()).chain(post.clone()).collect::<Vec<_>>())
        });
        match (text("do"), found, entry) {
            ("show", ..) => {
                self.open.set(true);
                self.shown.borrow_mut().clear();
                self.load();
            }
            ("hide", ..) => {
                self.open.set(false);
                self.asked.take();
            }
            ("refresh", ..) => self.load(),
            ("quit", ..) => if set_enabled(false).is_err() || !is_enabled() { self.app.quit() },
            ("accept", ..) => if let Some(work) = self.asked.take() { self.work(work) },
            ("cancel", ..) => drop(self.asked.take()),
            ("open", None, _) => self.open_app(&[]),
            ("open", Some(found), None) => self.open_app(&["--config", &found.config.name]),
            ("open", Some(found), Some(entry)) => self.open_app(&["--config", &found.config.name, "--snapshot", &entry[0].number.to_string()]),
            ("new", Some(found), _) => self.open_app(&["--config", &found.config.name, "--action", "new-snapshot"]),
            ("more", Some(found), _) => {
                *self.shown.borrow_mut().entry(found.config.name.clone()).or_insert(SHOWN) += MORE;
                self.describe();
            }
            ("clean", Some(found), _) => self.clean(&found.config),
            ("explore", Some(found), Some(entry)) => self.explore(&found.config, &entry),
            ("delete", Some(found), Some(entry)) => self.delete(&found.config, &entry),
            _ => {}
        }
    }

    /// Reads it again, now or when it changes its size.
    fn load(self: &Rc<Self>) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        let tray = self.clone();
        glib::spawn_future_local(async move {
            let found = tray.read().await;
            if tray.generation.get() != generation {
                return;
            }
            match found {
                Ok((found, all_hidden)) => {
                    let none = found.is_empty();
                    tray.found.replace(found.into_iter().map(Rc::new).collect());
                    if none {
                        tray.tell(&json!({ "is": "note", "text": if all_hidden { tr("All subvolumes are hidden") } else { tr("No configurations") } }));
                    } else {
                        tray.describe();
                    }
                }
                Err(e) => {
                    tray.found.take();
                    tray.tell(&json!({ "is": "note", "text": format!("{}\n{}", tr("Could not connect to snapperd"), snapper::describe_error(&e)) }));
                }
            }
        });
    }

    fn describe(&self) {
        let shown = self.shown.borrow();
        let configs: Vec<Value> = self.found.borrow().iter().map(|f| described(f, shown.get(&f.config.name).copied().unwrap_or(SHOWN))).collect();
        self.tell(&json!({ "is": "configs", "configs": configs }));
    }

    async fn read(self: &Rc<Self>) -> Result<(Vec<Found>, bool), zbus::Error> {
        let proxy = snapper::connect().await?;
        let mut configs = proxy.list_configs().await?;
        configs.sort_by(|a, b| (a.name != "root", &a.name).cmp(&(b.name != "root", &b.name)));
        let all = configs.len();
        let (hidden, _) = crate::preferences::load_hidden();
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
        let tray = self.clone();
        glib::spawn_future_local(async move {
            let Ok(mut signals) = proxy.inner().receive_all_signals().await else { return tray.watched.set(false) };
            while signals.next().await.is_some() {
                if !tray.open.get() || tray.pending.replace(true) {
                    continue;
                }
                let tray = tray.clone();
                glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
                    tray.pending.set(false);
                    if tray.open.get() {
                        tray.load();
                    }
                });
            }
            tray.watched.set(false);
        });
    }

    fn open_app(&self, options: &[&str]) {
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
        let (tray, config, shown) = (self.clone(), config.clone(), shown.to_vec());
        glib::spawn_future_local(async move {
            let Some(number) = shown.last().map(|s| s.number) else { return };
            let open = async {
                let proxy = snapper::connect().await?;
                let shown = snapper::Shown::new(&config.subvolume, config.is_lvm(), shown);
                snapper::mount(&proxy, &config.name, &shown, number, true).await
            };
            let failed = match open.await {
                Ok(folder) => {
                    gio::AppInfo::launch_default_for_uri(&gio::File::for_path(folder).uri(), gio::AppLaunchContext::NONE).err().map(|e| e.to_string())
                }
                Err(e) => Some(snapper::describe_error(&e)),
            };
            if let Some(e) = failed {
                tray.say(&e);
            }
        });
    }

    /// Asks in the panel.
    fn ask(&self, title: &str, text: &str, accept: &str, work: impl std::future::Future<Output = Result<String, String>> + 'static) {
        self.asked.replace(Some(Box::pin(work)));
        self.tell(&json!({ "is": "question", "title": title, "text": text, "accept": accept.replace('_', "") }));
    }

    /// And then says how it went.
    fn work(self: &Rc<Self>, work: Work) {
        let tray = self.clone();
        glib::spawn_future_local(async move {
            let result = work.await;
            tray.say(&result.unwrap_or_else(|e| e));
            if tray.open.get() {
                tray.load();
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
        assert_eq!(["KDE", "LXQt", "XFCE", "LXDE", "X-Cinnamon", ""].map(program_for), [QT, QT, GTK, GTK, GTK, GTK]);
    }

    #[test]
    fn what_the_panel_gets() {
        let config = Config { name: "home".into(), subvolume: "/home".into(), attrs: [("NUMBER_CLEANUP".to_owned(), "yes".to_owned())].into() };
        let snapshot = |number| Snapshot {
            subvolume: "/home".into(), number, kind: 0, pre_number: 0, date: 0, user: 0, description: format!("n{number}"), cleanup: String::new(), userdata: HashMap::new(),
        };
        let found = Found { config: config.clone(), entries: Ok((1..=7).map(|n| (snapshot(n), None)).collect()) };
        let seen = described(&found, 5);
        assert_eq!(seen["name"], "home");
        assert_eq!(seen["clean"], true);
        assert_eq!(seen["rows"].as_array().unwrap().len(), 5);
        assert_eq!((&seen["rows"][0]["number"], &seen["rows"][0]["title"]), (&json!(1), &json!("n1")));
        assert!(seen["more"].as_str().unwrap().contains('2'));
        assert_eq!(described(&found, 50)["more"], "");
        let denied = Found { config, entries: Err(zbus::Error::Failure("no".into())) };
        assert!(described(&denied, 5)["error"].as_str().unwrap().contains("no"));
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
