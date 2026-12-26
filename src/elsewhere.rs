//! Restores items of a snapshot to a folder chosen by the user, without touching the current
//! system. It is the user who writes, so nothing goes where they could not. Only reading what
//! they may not read in the snapshot is asked to the administrator helper.
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use gtk::gio;
use gtk::prelude::*;

use crate::changes;
use crate::i18n::tr;
use crate::window::Ui;

/// What to restore: snapshot `number` of a configuration, and where it is.
pub(crate) struct Source {
    pub config: String,
    pub number: u32,
    pub base: String,
    /// LVM: only mounted while it is read
    pub separate: bool,
}

/// Permissions and date, applied once written.
type Attributes = (u32, SystemTime);

enum Failure {
    /// The user may not read it in the snapshot
    Unreadable,
    Other(String),
}

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        Failure::Other(e.to_string())
    }
}

fn reading(e: io::Error) -> Failure {
    if e.kind() == ErrorKind::PermissionDenied { Failure::Unreadable } else { e.into() }
}

/// The last folder (or the item, if it is only one) that contains all of them.
fn common(paths: &[String]) -> &str {
    let Some((first, rest)) = paths.split_first() else { return "" };
    let mut end = first.len();
    for path in rest {
        while !(path.starts_with(&first[..end]) && matches!(path.as_bytes().get(end), None | Some(b'/'))) {
            end = first[..end].rfind('/').unwrap_or(0);
        }
    }
    &first[..end]
}

/// `name` in `folder`, or “name (2)” and so on if there is already something with that name.
fn free(folder: &Path, name: &OsStr) -> PathBuf {
    let bytes = name.as_bytes();
    let dot = bytes.iter().rposition(|b| *b == b'.').filter(|at| *at > 0).unwrap_or(bytes.len());
    let mut path = folder.join(name);
    let mut n = 2;
    while fs::symlink_metadata(&path).is_ok() {
        path = folder.join(OsString::from_vec([&bytes[..dot], format!(" ({n})").as_bytes(), &bytes[dot..]].concat()));
        n += 1;
    }
    path
}

/// Never over something that exists, nor through a link.
fn create(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)
}

/// Without the special bits: the new owner is the user.
fn finish(file: &File, (mode, modified): Attributes) -> io::Result<()> {
    file.set_modified(modified)?;
    file.set_permissions(Permissions::from_mode(mode & 0o777))
}

/// Copies an item, but not what a folder contains. The attributes of a folder are returned:
/// they could not allow writing inside it, which also changes its date.
fn copy(from: &Path, to: &Path) -> Result<Option<Attributes>, Failure> {
    let meta = fs::symlink_metadata(from).map_err(reading)?;
    let attributes = (meta.permissions().mode(), meta.modified()?);
    if meta.is_dir() {
        fs::create_dir_all(to)?;
        return Ok(Some(attributes));
    }
    if meta.is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(from).map_err(reading)?, to)?;
    } else if meta.is_file() {
        let mut source = File::open(from).map_err(reading)?;
        let mut file = create(to)?;
        // On Btrfs this shares the blocks
        if let Err(e) = io::copy(&mut source, &mut file).and_then(|_| finish(&file, attributes)) {
            let _ = fs::remove_file(to);
            return Err(e.into());
        }
    } else {
        return Err(Failure::Other(io::Error::from(ErrorKind::Unsupported).to_string()));
    }
    Ok(None)
}

/// What the helper answers to `fetch`: “kind mode date”, and then the contents.
#[derive(Default)]
struct Fetched {
    kind: u8,
    attributes: Option<Attributes>,
    file: Option<File>,
}

impl Fetched {
    fn add(&mut self, data: &[u8], to: &Path) -> io::Result<()> {
        if self.attributes.is_none() {
            let bad = || io::Error::from(ErrorKind::InvalidData);
            let text = std::str::from_utf8(data).map_err(|_| bad())?;
            let mut fields = text.split(' ');
            let mut next = || fields.next().ok_or_else(bad);
            let (kind, mode, date) = (next()?, next()?, next()?);
            let seconds: i64 = date.parse().map_err(|_| bad())?;
            let distance = Duration::from_secs(seconds.unsigned_abs());
            let date = if seconds < 0 { SystemTime::UNIX_EPOCH - distance } else { SystemTime::UNIX_EPOCH + distance };
            self.kind = *kind.as_bytes().first().ok_or_else(bad)?;
            self.attributes = Some((u32::from_str_radix(mode, 8).map_err(|_| bad())?, date));
            return match self.kind {
                b'd' => fs::create_dir_all(to),
                b'f' => create(to).map(|file| self.file = Some(file)),
                _ => Ok(()),
            };
        }
        match &mut self.file {
            Some(file) => file.write_all(data),
            None => std::os::unix::fs::symlink(OsStr::from_bytes(data), to),
        }
    }
}

async fn fetch(from: &Path, to: &Path) -> Result<Option<Attributes>, String> {
    let mut fetched = Fetched::default();
    let mut written = Ok(());
    let answer = crate::admin::request("fetch", &[from], |data| {
        if written.is_ok() {
            written = fetched.add(data, to);
        }
    }).await;
    let result = answer.map(|_| ()).and_then(|()| {
        written.and_then(|()| match (&fetched.file, fetched.attributes) {
            (Some(file), Some(attributes)) => finish(file, attributes),
            _ => Ok(()),
        }).map_err(|e| e.to_string())
    });
    if result.is_err() && fetched.file.is_some() {
        let _ = fs::remove_file(to);
    }
    result.map(|()| fetched.attributes.filter(|_| fetched.kind == b'd'))
}

/// Asks for a folder and restores `paths` (canonical forms) to it, inside the last folder that
/// contains them all.
pub(crate) async fn restore(ui: &Rc<Ui>, source: Source, mut paths: Vec<String>) {
    let title = tr("Restore to another folder…").trim_end_matches('…');
    let chooser = gtk::FileDialog::builder().title(title).modal(true).build();
    // Dismissed, or not in this computer
    let Some(folder) = chooser.select_folder_future(Some(&ui.window)).await.ok().and_then(|f| f.path()) else { return };
    // Meanwhile the snapshot is not deleted from here
    let Some(_lock) = crate::window::lock_config(ui, &source.config) else { return };
    let op = ui.ops.start(title);

    let mounted = match ui.proxy().filter(|_| source.separate) {
        Some(proxy) => match crate::browser::mount_for_read(&proxy, &source.config, &[source.number]).await {
            Ok(mounted) => Some((proxy, mounted)),
            Err(e) => return op.failed(&crate::snapper::describe_error(&e)),
        },
        None => None,
    };

    // Each folder before what it contains
    paths.sort();
    let shared = common(&paths).to_owned();
    let name = changes::unescape(shared.rsplit('/').next().unwrap_or_default());
    let name = if name.is_empty() { source.config.clone().into_bytes() } else { name };
    let top = free(&folder, OsStr::from_bytes(&name));

    let total = paths.len() as u32;
    let (mut done, mut problems, mut folders) = (0, Vec::new(), Vec::new());
    for (index, path) in paths.iter().enumerate() {
        op.progress(index as u32, total, &changes::display(path));
        let from = changes::join(&source.base, path);
        let to = if path.len() == shared.len() { top.clone() } else { top.join(OsStr::from_bytes(&changes::unescape(&path[shared.len() + 1..]))) };
        let copied = {
            let (from, to) = (from.clone(), to.clone());
            gio::spawn_blocking(move || {
                if let Some(parent) = to.parent() {
                    fs::create_dir_all(parent)?;
                }
                copy(&from, &to)
            }).await.unwrap_or_else(|_| Err(Failure::Other(tr("Could not read the snapshot").into())))
        };
        let copied = match copied {
            Err(Failure::Unreadable) => fetch(&from, &to).await,
            Err(Failure::Other(e)) => Err(e),
            Ok(attributes) => Ok(attributes),
        };
        match copied {
            Ok(attributes) => {
                done += 1;
                folders.extend(attributes.map(|a| (to, a)));
            }
            // Without authorization nothing else would be read either
            Err(e) if e == crate::privileged::AUTH_CANCELLED || e == crate::privileged::NOT_AUTHORIZED => {
                problems.push(crate::privileged::display_error(&e).to_owned());
                break;
            }
            Err(e) => problems.push(format!("{}: {}", changes::display(path), crate::privileged::display_error(&e))),
        }
    }
    // From the inside out
    for (path, (mode, modified)) in folders.into_iter().rev() {
        let _ = File::open(&path).and_then(|f| finish(&f, (mode | 0o700, modified)));
    }
    if let Some((proxy, mounted)) = mounted {
        crate::browser::release(&proxy, &source.config, mounted).await;
    }

    let place = top.display();
    if problems.is_empty() {
        op.done(&format!("{}: {place}", crate::trf!("{done} items restored", done = done)));
    } else if done > 0 {
        op.warning(&format!("{}: {place}", crate::trf!("{done} items restored, with warnings", done = done)), &problems.join("\n"));
    } else {
        op.failed(&problems.join("\n"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_contains_all_the_items() {
        let of = |paths: &[&str]| common(&paths.iter().map(|p| p.to_string()).collect::<Vec<_>>()).to_owned();
        assert_eq!(of(&["/etc/hosts"]), "/etc/hosts");
        assert_eq!(of(&["/etc/fstab", "/etc/hosts"]), "/etc");
        assert_eq!(of(&["/srv/old", "/srv/old/a", "/srv/old/b/c"]), "/srv/old");
        assert_eq!(of(&["/etc/ab", "/etc/abc"]), "/etc");
        assert_eq!(of(&["/etc/ñu", "/etc/ño"]), "/etc");
        assert_eq!(of(&["/etc/a", "/opt/b"]), "");
    }

    #[test]
    fn copies_without_overwriting() {
        let root = std::env::temp_dir().join(format!("checkpoints-elsewhere-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (old, new) = (root.join("old"), root.join("new"));
        fs::create_dir_all(old.join("dir")).unwrap();
        fs::create_dir_all(&new).unwrap();
        fs::write(old.join("a.txt"), "old").unwrap();
        fs::set_permissions(old.join("a.txt"), Permissions::from_mode(0o4755)).unwrap();
        std::os::unix::fs::symlink("nowhere", old.join("link")).unwrap();
        fs::write(new.join("a.txt"), "mine").unwrap();

        assert!(copy(&old.join("a.txt"), &new.join("a.txt")).is_err());
        let to = free(&new, OsStr::new("a.txt"));
        assert_eq!(to, new.join("a (2).txt"));
        assert!(copy(&old.join("a.txt"), &to).is_ok_and(|a| a.is_none()));
        assert_eq!(fs::read(new.join("a.txt")).unwrap(), b"mine");
        assert_eq!(fs::read(&to).unwrap(), b"old");
        let meta = |p: &Path| fs::symlink_metadata(p).unwrap();
        assert_eq!(meta(&to).permissions().mode() & 0o7777, 0o755);
        assert_eq!(meta(&to).modified().unwrap(), meta(&old.join("a.txt")).modified().unwrap());
        assert!(copy(&old.join("link"), &new.join("link")).is_ok());
        assert_eq!(fs::read_link(new.join("link")).unwrap(), Path::new("nowhere"));
        assert!(copy(&old.join("dir"), &new.join("dir")).is_ok_and(|a| a.is_some()));
        assert_eq!(free(&new, OsStr::new(".bashrc")), new.join(".bashrc"));
        assert_eq!(free(&new, OsStr::new("dir")), new.join("dir (2)"));

        // What the helper sends
        let mut fetched = Fetched::default();
        let to = new.join("fetched");
        for data in [&b"f 640 1000"[..], b"one ", b"two"] {
            fetched.add(data, &to).unwrap();
        }
        assert_eq!(fs::read(&to).unwrap(), b"one two");
        assert_eq!(fetched.attributes, Some((0o640, SystemTime::UNIX_EPOCH + Duration::from_secs(1000))));
        assert!(Fetched::default().add(b"f 640 1000", &to).is_err());
        assert!(Fetched::default().add(b"nonsense", &to).is_err());

        // Through the helper itself, which only reads snapshots
        let snapshot = root.join(".snapshots/1/snapshot");
        fs::create_dir_all(snapshot.join("dir")).unwrap();
        fs::write(snapshot.join("big"), vec![7; 200_000]).unwrap();
        std::os::unix::fs::symlink("nowhere", snapshot.join("link")).unwrap();
        gtk::glib::MainContext::new().block_on(async {
            crate::admin::local(root.to_str().unwrap()).await;
            for (name, folder) in [("big", false), ("link", false), ("dir", true)] {
                let to = new.join("from-helper").with_extension(name);
                assert_eq!(fetch(&snapshot.join(name), &to).await.unwrap().is_some(), folder);
                assert!(fs::symlink_metadata(&to).is_ok());
            }
            assert!(fetch(&old.join("a.txt"), &new.join("refused")).await.is_err());
        });
        assert_eq!(fs::read(new.join("from-helper.big")).unwrap(), vec![7; 200_000]);
        assert!(!new.join("refused").exists());
        fs::remove_dir_all(&root).unwrap();
    }
}
