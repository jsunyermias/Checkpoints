//! The example data of the tour (see src/tour.rs): a snapperd of this same process, without the
//! system bus. While it is on, nothing of the real Snapper is read or changed.

use std::collections::HashMap;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use crate::snapper::{SnapperProxy, CONTENT, CREATED, DELETED};

/// The folder with the example files. Set once, before anything is read: from then on every
/// connection to Snapper of this process is to the example.
static FOLDER: OnceLock<PathBuf> = OnceLock::new();

/// When it was first read. The dates have to be the same each time: a snapshot with another date is
/// another one, and would not be compared.
static START: OnceLock<i64> = OnceLock::new();

pub fn is_on() -> bool {
    FOLDER.get().is_some()
}

/// The pair that the tour opens.
pub const PAIR: (&str, u32) = ("root", 41);

/// Of each file: what it had before and what it has now.
type Example = (&'static str, Option<&'static str>, Option<&'static str>);
const FILES: [Example; 8] = [
    ("etc/fstab", Some("UUID=1234 / btrfs defaults 0 0\n"), Some("UUID=1234 / btrfs defaults 0 0\n")),
    ("etc/hostname", Some("computer\n"), Some("computer\n")),
    ("etc/locale.conf", Some("LANG=C.UTF-8\n"), Some("LANG=C.UTF-8\n")),
    ("etc/ssh/sshd_config", Some("Port 22\n"), Some("Port 22\nPermitRootLogin no\n")),
    ("etc/timezone", Some("UTC\n"), None),
    ("etc/vconsole.conf", None, Some("KEYMAP=us\n")),
    ("usr/share/doc/README", Some("1.0\n"), Some("1.1\n")),
    ("usr/share/doc/NEWS", None, Some("1.1\n")),
];

fn status((_, old, new): &Example) -> Option<u32> {
    match (old, new) {
        (None, _) => Some(CREATED),
        (_, None) => Some(DELETED),
        (old, new) => (old != new).then_some(CONTENT),
    }
}

/// Turns the example on, with its files in a new folder of `parent`.
pub fn start(parent: &Path) -> std::io::Result<()> {
    let folder = parent.join(format!("checkpoints-tour-{}", std::process::id()));
    std::fs::create_dir(&folder)?;
    for (path, old, new) in FILES {
        for (number, text) in [(PAIR.1, old), (PAIR.1 + 1, new)] {
            let path = folder.join(number.to_string()).join(path);
            // Also the folder of one that is not there: it is that of others
            std::fs::create_dir_all(path.parent().unwrap_or(&folder))?;
            if let Some(text) = text {
                std::fs::write(path, text)?;
            }
        }
    }
    FOLDER.set(folder).map_err(|_| std::io::ErrorKind::AlreadyExists.into())
}

pub fn stop() {
    if let Some(folder) = FOLDER.get() {
        let _ = std::fs::remove_dir_all(folder);
    }
}

type Row = (u32, u16, u32, i64, u32, String, String, HashMap<String, String>);
type Config = (String, String, HashMap<String, String>);

fn configs() -> Vec<Config> {
    let config = |name: &str, path: &str, timeline: &str| {
        let attrs = [("FSTYPE", "btrfs"), ("TIMELINE_CREATE", timeline), ("TIMELINE_CLEANUP", timeline), ("NUMBER_CLEANUP", "yes")];
        (name.into(), path.into(), attrs.map(|(k, v)| (k.to_owned(), v.to_owned())).into())
    };
    vec![config("root", "/", "no"), config("home", "/home", "yes"), config("photos", "/srv/photos", "no")]
}

fn snapshots(config: &str) -> Vec<Row> {
    const HOUR: i64 = 3600;
    // Number, kind, pre, hours ago, description, cleanup
    let rows: &[(u32, u16, u32, i64, &str, &str)] = match config {
        "root" => &[
            (1, 0, 0, 24 * 90, "first root filesystem", ""),
            (37, 1, 0, 24 * 9, "firewall", "number"),
            (38, 2, 37, 24 * 9, "", "number"),
            (40, 0, 0, 24 * 4, "boot", "number"),
            (41, 1, 0, 5, "system upgrade", "number"),
            (42, 2, 41, 5, "", "number"),
        ],
        "home" => &[
            (118, 0, 0, 48, "timeline", "timeline"),
            (119, 0, 0, 24, "timeline", "timeline"),
            (120, 0, 0, 1, "timeline", "timeline"),
        ],
        _ => &[(3, 0, 0, 24 * 20, "", "")],
    };
    let now = *START.get_or_init(|| gtk::glib::real_time() / 1_000_000);
    let row = |number, kind, pre, hours: i64, description: &str, cleanup: &str| -> Row {
        (number, kind, pre, now - hours * HOUR, 0, description.into(), cleanup.into(), HashMap::new())
    };
    std::iter::once(row(0, 0, 0, 0, "current", ""))
        .chain(rows.iter().map(|&(number, kind, pre, hours, description, cleanup)| row(number, kind, pre, hours, description, cleanup)))
        .collect()
}

/// What the window asks for to be read. Everything else, and so whatever changes something, is an
/// unknown method.
struct Simulated;

fn unknown() -> zbus::fdo::Error {
    zbus::fdo::Error::Failed("error.unknown_snapshot".into())
}

#[zbus::interface(name = "org.opensuse.Snapper")]
impl Simulated {
    fn list_configs(&self) -> Vec<Config> {
        configs()
    }

    fn get_config(&self, config: &str) -> zbus::fdo::Result<Config> {
        configs().into_iter().find(|c| c.0 == config).ok_or_else(unknown)
    }

    fn list_snapshots(&self, config: &str) -> Vec<Row> {
        snapshots(config)
    }

    fn get_snapshot(&self, config: &str, number: u32) -> zbus::fdo::Result<Row> {
        snapshots(config).into_iter().find(|s| s.0 == number).ok_or_else(unknown)
    }

    fn get_mount_point(&self, _config: &str, number: u32) -> String {
        FOLDER.get().map(|f| f.join(number.to_string()).to_string_lossy().into_owned()).unwrap_or_default()
    }

    fn create_comparison(&self, _config: &str, _number1: u32, _number2: u32) -> u32 {
        FILES.iter().filter_map(status).count() as u32
    }

    fn get_files(&self, _config: &str, _number1: u32, _number2: u32) -> Vec<(String, u32)> {
        FILES.iter().filter_map(|f| Some((format!("/{}", f.0), status(f)?))).collect()
    }

    fn delete_comparison(&self, _config: &str, _number1: u32, _number2: u32) {}
}

/// They answer until the process ends.
static SERVERS: Mutex<Vec<zbus::Connection>> = Mutex::new(Vec::new());

/// As `snapper::connect`, to the example.
pub async fn connect() -> zbus::Result<SnapperProxy<'static>> {
    let (ours, theirs) = UnixStream::pair()?;
    let (ours, theirs) = (zbus::connection::Builder::async_io_unix_stream(ours), zbus::connection::Builder::async_io_unix_stream(theirs));
    let guid = zbus::Guid::generate();
    let (client, server) = futures_util::future::try_join(
        ours.p2p().build(),
        theirs.server(guid)?.p2p().serve_at("/org/opensuse/Snapper", Simulated)?.build(),
    ).await?;
    let proxy = SnapperProxy::new(&client).await?;
    SERVERS.lock().unwrap_or_else(|e| e.into_inner()).push(server);
    Ok(proxy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_is_read_and_nothing_can_change_it() {
        let parent = std::env::temp_dir();
        start(&parent).unwrap();
        assert!(is_on());
        gtk::glib::MainContext::new().block_on(async {
            let proxy = crate::snapper::connect().await.unwrap();
            assert!(!proxy.inner().connection().is_bus());
            let (config, number) = PAIR;
            let configs = proxy.list_configs().await.unwrap();
            let subvolume = &configs.iter().find(|c| c.name == config).unwrap().subvolume;
            let list = crate::snapper::list(&proxy, config, subvolume).await.unwrap();
            assert!(list.iter().any(|s| s.number == number + 1 && s.pre_number == number));
            let shown = crate::snapper::Shown::new(subvolume, false, list);
            // The tour is read at its own pace
            std::thread::sleep(std::time::Duration::from_millis(1100));
            let tree = crate::snapper::compare(&proxy, config, &shown, [number, number + 1], |_| {}).await.unwrap();
            assert_eq!(tree.total, 5);
            let folder = crate::snapper::mount_point(&proxy, config, number + 1).await.unwrap();
            assert!(Path::new(&folder).starts_with(&parent) && Path::new(&folder).join("etc/fstab").exists());
            assert!(proxy.delete_snapshots(config, &[number]).await.is_err_and(|e| crate::snapper::is_unknown_method(&e)));
            assert!(crate::snapper::hold(config).await.is_err());
            assert!(crate::admin::request("run", &["true"], |_| {}).await.is_err());
        });
        stop();
        assert!(!FOLDER.get().unwrap().exists());
    }
}
