//! Checkpoints Extension, in About: what it is, and installing it for this user.
//! The files are those of this version, so nothing is downloaded and both understand each other.
//! It is brought up to date by itself when Checkpoints is newer. Those that were installed with
//! packages, and the panels of the system tray, are updated with the package manager if the user wants.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::{fs, io};

use adw::prelude::*;
use gtk::{gio, glib};

use crate::i18n::tr;
use crate::packages::{self, number};
use crate::window::Ui;

const UUID: &str = "checkpoints@jsunyermias.github.io";
const METADATA: &str = include_str!("../extension/metadata.json");
const FILES: [(&str, &[u8]); 12] = [
    ("metadata.json", METADATA.as_bytes()),
    ("extension.js", include_bytes!("../extension/extension.js")),
    ("create.js", include_bytes!("../extension/create.js")),
    ("dialogs.js", include_bytes!("../extension/dialogs.js")),
    ("prefs.js", include_bytes!("../extension/prefs.js")),
    ("snapper.js", include_bytes!("../extension/snapper.js")),
    ("stylesheet.css", include_bytes!("../extension/stylesheet.css")),
    ("stylesheet-light.css", include_bytes!("../extension/stylesheet-light.css")),
    ("icons/checkpoints-symbolic.svg", include_bytes!("../extension/icons/checkpoints-symbolic.svg")),
    ("schemas/org.gnome.shell.extensions.checkpoints.gschema.xml",
        include_bytes!("../extension/schemas/org.gnome.shell.extensions.checkpoints.gschema.xml")),
    ("schemas/gschemas.compiled", include_bytes!("../extension/schemas/gschemas.compiled")),
    ("LICENSE", include_bytes!("../LICENSE")),
];

/// The value of a key of the metadata: a text or a list, without its quotes or brackets.
fn field<'a>(metadata: &'a str, key: &str) -> Option<&'a str> {
    // The same text may also be a value, or a key of something inside
    let value = metadata.match_indices(&format!("\"{key}\"")).filter(|(at, _)| depth(&metadata[..*at]) == 1)
        .find_map(|(at, name)| metadata[at + name.len()..].trim_start().strip_prefix(':'))?.trim_start();
    let close = match value.chars().next()? {
        '"' => '"',
        '[' => ']',
        _ => return None,
    };
    Some(value[1..].split_once(close)?.0)
}

/// How many objects are open after a piece of JSON.
fn depth(text: &str) -> i32 {
    let (mut open, mut quoted, mut escaped) = (0, false, false);
    for c in text.chars() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = quoted,
            '"' => quoted = !quoted,
            '{' if !quoted => open += 1,
            '}' if !quoted => open -= 1,
            _ => {}
        }
    }
    open
}

fn version(metadata: &str) -> Option<&str> {
    field(metadata, "version-name")
}

/// The versions of GNOME Shell it works with.
fn supported() -> impl Iterator<Item = &'static str> {
    field(METADATA, "shell-version").unwrap_or_default().split(|c: char| !c.is_ascii_digit()).filter(|v| !v.is_empty())
}

fn folder(data: &Path) -> PathBuf {
    data.join("gnome-shell/extensions").join(UUID)
}

/// Whether there is nothing to install: this version for the user or, if they have none, any for
/// the whole system, which its package updates.
fn installed(user: &Path, system: &[PathBuf]) -> bool {
    let read = |data: &Path| fs::read_to_string(folder(data).join("metadata.json")).ok();
    match read(user) {
        // A newer one is not replaced
        Some(metadata) => version(&metadata).and_then(number) >= version(METADATA).and_then(number),
        None => system.iter().any(|data| read(data).is_some()),
    }
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Everything is written aside first: what was installed is only replaced by something complete.
fn install(data: &Path, catalogs: &[PathBuf]) -> io::Result<()> {
    let target = folder(data);
    let own = |what: &str| target.with_extension(format!("{what}-{}", std::process::id()));
    let (new, old) = (own("new"), own("old"));
    remove(&new)?;
    remove(&old)?;
    let write = || {
        for (name, contents) in FILES {
            let path = new.join(name);
            fs::create_dir_all(path.parent().unwrap_or(&new))?;
            fs::write(path, contents)?;
        }
        // <locale>/LC_MESSAGES/<domain>.mo, wherever they are
        for catalog in catalogs {
            let start = catalog.ancestors().nth(3).unwrap_or(catalog);
            let path = new.join("locale").join(catalog.strip_prefix(start).unwrap_or(catalog));
            fs::create_dir_all(path.parent().unwrap_or(&new))?;
            fs::write(path, fs::read(catalog)?)?;
        }
        let replaced = match fs::rename(&target, &old) {
            Ok(()) => true,
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) => return Err(e),
        };
        fs::rename(&new, &target).map_err(|e| match replaced.then(|| fs::rename(&old, &target)) {
            Some(Err(back)) => io::Error::other(format!("{e}\n{}: {back}", old.display())),
            _ => e,
        })
    };
    let result = write();
    if result.is_err() {
        let _ = remove(&new);
    } else {
        let _ = remove(&old);
    }
    result
}

/// Turns it on in the settings of the user, for the next session.
fn enable() -> Result<(), glib::BoolError> {
    let schema = gio::SettingsSchemaSource::default().and_then(|s| s.lookup("org.gnome.shell", true));
    if !schema.is_some_and(|s| s.has_key("enabled-extensions") && s.has_key("disabled-extensions")) {
        return Ok(());
    }
    let settings = gio::Settings::new("org.gnome.shell");
    let list = |key: &str| settings.strv(key).iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let mut enabled = list("enabled-extensions");
    if !enabled.iter().any(|e| e == UUID) {
        enabled.push(UUID.into());
        settings.set_strv("enabled-extensions", enabled)?;
    }
    let mut disabled = list("disabled-extensions");
    if disabled.iter().any(|e| e == UUID) {
        disabled.retain(|e| e != UUID);
        settings.set_strv("disabled-extensions", disabled)?;
    }
    gio::Settings::sync();
    Ok(())
}

async fn shell(interface: &str, method: &str, arguments: glib::Variant) -> Option<glib::Variant> {
    let bus = gio::bus_get_future(gio::BusType::Session).await.ok()?;
    bus.call_future(Some("org.gnome.Shell"), "/org/gnome/Shell", interface, method, Some(&arguments), None,
        gio::DBusCallFlags::NO_AUTO_START, 3000).await.ok()
}

/// The version of GNOME Shell of this session, if it is the one running.
async fn shell_version() -> Option<String> {
    let answer = shell("org.freedesktop.DBus.Properties", "Get", ("org.gnome.Shell", "ShellVersion").to_variant()).await?;
    answer.child_value(0).as_variant()?.get()
}

/// The version of the extension that GNOME Shell read when the session started.
async fn loaded() -> Option<String> {
    let answer = shell("org.gnome.Shell.Extensions", "GetExtensionInfo", (UUID,).to_variant()).await?;
    let (info,) = answer.get::<(HashMap<String, glib::Variant>,)>()?;
    info.get("version-name")?.get()
}

async fn show_state(row: &adw::ActionRow, button: &gtk::Button) {
    let works = shell_version().await.is_some_and(|v| supported().any(|s| v.split('.').next() == Some(s)));
    let there = installed(&glib::user_data_dir(), &glib::system_data_dirs());
    let state = if !works {
        crate::trf!("It needs GNOME Shell {version}", version = supported().collect::<Vec<_>>().join(", "))
    } else if !there {
        String::new()
    } else if loaded().await.is_none_or(|v| for_user().is_some_and(|m| version(&m) != Some(&v))) {
        tr("Installed. Log out and back in to start using it.").into()
    } else {
        tr("Installed").into()
    };
    let what = tr("Take, explore, open and delete snapshots from the top bar of GNOME.");
    row.set_subtitle(&if state.is_empty() { what.to_owned() } else { format!("{what}\n\n{state}") });
    button.set_visible(works && !there);
}

/// The metadata of the one installed for the user.
fn for_user() -> Option<String> {
    fs::read_to_string(folder(&glib::user_data_dir()).join("metadata.json")).ok()
}

/// Whether the one of the user is from an older version of Checkpoints. One that is not ours, or
/// that is a link to the sources, is left alone.
fn is_old(data: &Path) -> bool {
    let folder = folder(data);
    let linked = fs::symlink_metadata(&folder).is_ok_and(|meta| meta.is_symlink());
    let there = fs::read_to_string(folder.join("metadata.json")).ok().and_then(|m| number(version(&m)?));
    !linked && there.is_some_and(|there| Some(there) < version(METADATA).and_then(number))
}

/// Once a day: what depends on Checkpoints is asked for.
fn is_time() -> bool {
    let file = glib::user_cache_dir().join("snapper-gtk").join("updates");
    let day = std::time::Duration::from_secs(24 * 60 * 60);
    let recent = fs::metadata(&file).and_then(|meta| meta.modified())
        .is_ok_and(|then| then.elapsed().is_ok_and(|time| time < day));
    if recent {
        return false;
    }
    // If it cannot be written, it would be at every start
    fs::create_dir_all(file.parent().unwrap_or(&file)).and_then(|()| fs::write(&file, "")).is_ok()
}

/// When the window opens, without holding it up.
pub(crate) fn keep_updated(ui: &Rc<Ui>) {
    // What is being tried does not touch what is installed
    if crate::preview() || crate::demo::is_on() {
        return;
    }
    let weak = Rc::downgrade(ui);
    glib::spawn_future_local(async move {
        let (data, catalogs) = (glib::user_data_dir(), crate::i18n::catalogs());
        // It stays on or off, as it was
        let updated = gio::spawn_blocking(move || is_old(&data).then(|| install(&data, &catalogs))).await;
        match updated {
            Ok(Some(Ok(()))) if loaded().await.is_some() => {
                let Some(ui) = weak.upgrade() else { return };
                ui.toast(&crate::trf!("{name} has been updated. Log out and back in to start using it.", name = "Checkpoints Extension"));
            }
            Ok(Some(Err(e))) => glib::g_warning!("snapper-gtk", "Could not update the extension: {e}"),
            _ => {}
        }
        if !is_time() {
            return;
        }
        let found = match packages::updates(env!("CARGO_PKG_VERSION")).await {
            Ok(found) => found,
            // Not every system has PackageKit: its own package manager is enough
            Err(e) => return glib::g_debug!("snapper-gtk", "PackageKit: {e}"),
        };
        if let Some(ui) = weak.upgrade().filter(|_| !found.is_empty()) {
            offer(&ui, found);
        }
    });
}

fn offer(ui: &Rc<Ui>, found: Vec<String>) {
    let name = packages::names(&found);
    let toast = adw::Toast::builder()
        .title(crate::trf!("There is a new version of {name}", name = name))
        .use_markup(false)
        .button_label(tr("Update"))
        .timeout(0)
        .build();
    let weak = Rc::downgrade(ui);
    toast.connect_button_clicked(move |_| {
        let Some(ui) = weak.upgrade() else { return };
        let (op, found) = (ui.ops.start(&crate::trf!("Updating {name}", name = name)), found.clone());
        // Closing the window does not stop it
        let working = crate::window::working(&ui);
        glib::spawn_future_local(async move {
            let _working = working;
            match packages::update(&found).await {
                Ok(()) => op.done(tr("Installed. Log out and back in to start using it.")),
                Err(e) => op.failed(&e.to_string()),
            }
        });
    });
    ui.toasts.add_toast(toast);
}

/// The row for About. Its state is read in the background.
pub(crate) fn row() -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title("Checkpoints Extension")
        .subtitle(tr("Take, explore, open and delete snapshots from the top bar of GNOME."))
        .use_markup(false)
        .build();
    let button = gtk::Button::builder().label(tr("Install")).valign(gtk::Align::Center).visible(false).build();
    row.add_suffix(&button);
    let weak = row.downgrade();
    button.connect_clicked(move |button| {
        let (weak, button) = (weak.clone(), button.clone());
        button.set_sensitive(false);
        glib::spawn_future_local(async move {
            let (data, catalogs) = (glib::user_data_dir(), crate::i18n::catalogs());
            let result = gio::spawn_blocking(move || install(&data, &catalogs)).await
                .unwrap_or_else(|_| Err(io::ErrorKind::Other.into()));
            button.set_sensitive(true);
            let Some(row) = weak.upgrade() else { return };
            match result {
                Ok(()) => {
                    let enabled = enable();
                    show_state(&row, &button).await;
                    if let Err(e) = enabled {
                        row.set_subtitle(&format!("{}\n\n{}", row.subtitle().unwrap_or_default(), e.message));
                    }
                }
                Err(e) => row.set_subtitle(&e.to_string()),
            }
        });
    });
    let shown = row.clone();
    glib::spawn_future_local(async move { show_state(&shown, &button).await });
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_every_file_of_the_extension() {
        fn walk(folder: &Path, root: &Path, found: &mut Vec<String>) {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() { walk(&path, root, found) } else { found.push(path.strip_prefix(root).unwrap().to_str().unwrap().into()) }
            }
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("extension");
        let mut found = vec!["LICENSE".to_owned()];
        walk(&root, &root, &mut found);
        found.sort();
        let mut own = FILES.map(|(name, _)| name.to_owned());
        own.sort();
        assert_eq!(own.as_slice(), found);
        assert_eq!(version(METADATA), Some(env!("CARGO_PKG_VERSION")));
        assert_eq!(version(r#"{"version-name":"0.2.6","shell-version":["48"]}"#), Some("0.2.6"));
        assert_eq!(version(r#"{"description":"version-name","version-name":"0.2.7"}"#), Some("0.2.7"));
        assert_eq!(version(r#"{"other":{"version-name":"0.1.0"},"a":"\"}{","version-name":"0.2.8"}"#), Some("0.2.8"));
        assert_eq!(supported().collect::<Vec<_>>(), ["48", "49", "50", "51"]);
    }

    #[test]
    fn installs_and_replaces() {
        let root = std::env::temp_dir().join(format!("checkpoints-companion-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (user, system) = (root.join("user"), [root.join("system")]);
        fs::create_dir_all(&root).unwrap();
        let catalog = root.join("share/es/LC_MESSAGES/snapper-gtk.mo");
        fs::create_dir_all(catalog.parent().unwrap()).unwrap();
        fs::write(&catalog, "catalog").unwrap();
        assert!(!installed(&user, &system) && !is_old(&user));

        // The one of the system is left to its package
        fs::create_dir_all(folder(&system[0])).unwrap();
        fs::write(folder(&system[0]).join("metadata.json"), r#"{"version-name": "0.0.1"}"#).unwrap();
        assert!(installed(&user, &system));

        // An older one of the user is replaced, with nothing left of it
        fs::create_dir_all(folder(&user)).unwrap();
        fs::write(folder(&user).join("metadata.json"), "{\n  \"version-name\": \"0.0.1\",\n}").unwrap();
        fs::write(folder(&user).join("old.js"), "").unwrap();
        assert!(!installed(&user, &system) && is_old(&user));
        // Unless the new one cannot be complete
        assert!(install(&user, &[root.join("share/fr/LC_MESSAGES/snapper-gtk.mo")]).is_err());
        assert!(folder(&user).join("old.js").exists());
        install(&user, &[catalog]).unwrap();
        assert!(installed(&user, &system) && !is_old(&user) && !folder(&user).join("old.js").exists());
        assert_eq!(fs::read(folder(&user).join("locale/es/LC_MESSAGES/snapper-gtk.mo")).unwrap(), b"catalog");
        assert!(folder(&user).join("icons/checkpoints-symbolic.svg").exists());
        assert_eq!(fs::read_dir(user.join("gnome-shell/extensions")).unwrap().count(), 1);
        // A newer one stays
        fs::write(folder(&user).join("metadata.json"), "{\n  \"version-name\": \"99.0.0\",\n}").unwrap();
        assert!(installed(&user, &system) && !is_old(&user));
        // Nor one that is not ours, nor the sources
        fs::write(folder(&user).join("metadata.json"), "{}").unwrap();
        assert!(!is_old(&user));
        fs::write(folder(&user).join("metadata.json"), r#"{"version-name": "0.0.1"}"#).unwrap();
        let sources = root.join("sources");
        fs::rename(folder(&user), &sources).unwrap();
        std::os::unix::fs::symlink(&sources, folder(&user)).unwrap();
        assert!(!is_old(&user));
        fs::remove_dir_all(&root).unwrap();
    }
}
