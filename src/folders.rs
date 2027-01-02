//! What a folder of a snapshot has, read from the snapshot itself: for the comparison of several.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gtk::gio;

use crate::breadcrumbs::canonical;
use crate::changes::{Class, Tree};
use crate::i18n::tr;
use crate::snapper::{self, SnapperProxy};

pub(crate) fn match_failure(number: u32, path: &Path, reason: &str) -> String {
    let target = if number == 0 {
        tr("Current system").to_owned()
    } else {
        format!("#{number}")
    };
    let folder = Path::new("/").join(path);
    format!(
        "{}\n{target} · {}\n{reason}",
        tr("Could not match folders"),
        folder.display()
    )
}

/// Something shown in an explorer.
pub(crate) struct Item {
    pub(crate) name: OsString,
    pub(crate) kind: Kind,
    pub(crate) class: Option<Class>,
    /// What changed inside a folder
    pub(crate) summary: String,
    /// Not in the snapshot: created later
    pub(crate) missing: bool,
}

impl Item {
    pub(crate) fn plain((name, kind): (OsString, Kind)) -> Self {
        Self { name, kind, class: None, summary: String::new(), missing: false }
    }
}

/// Leaves what changed from the snapshot to the current system (`subvolume`), and adds what
/// was created later, which the snapshot does not have. It reads the disk.
pub(crate) fn only_changes(
    entries: Vec<(OsString, Kind)>, tree: &Tree, subvolume: &Path, path: &Path, filter: Option<Class>,
) -> Vec<Item> {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let Some(folder) = tree.find(&canonical(path)) else { return Vec::new() };
    let mut kinds: std::collections::HashMap<OsString, Kind> = entries.into_iter().collect();
    let mut items: Vec<Item> = tree.node(folder).children.iter()
        .filter(|(_, i)| tree.matches(**i, filter))
        .map(|(name, i)| {
            let node = tree.node(*i);
            let name = OsString::from_vec(crate::changes::unescape(name));
            let found = kinds.remove(&name);
            let kind = found.unwrap_or_else(|| {
                let now = subvolume.join(path).join(OsStr::from_bytes(name.as_bytes()));
                if !node.children.is_empty() || now.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                    Kind::Directory
                } else {
                    Kind::File
                }
            });
            let summary = if node.children.is_empty() { String::new() } else { node.counts.summary() };
            Item { name, kind, class: node.status.map(Class::of), summary, missing: found.is_none() }
        })
        .collect();
    items.sort_by(|a, b| b.kind.is_dir().cmp(&a.kind.is_dir()).then_with(|| a.name.cmp(&b.name)));
    items
}

/// What an explorer has to read for a folder of a snapshot.
pub(crate) struct Wanted {
    pub(crate) number: u32,
    pub(crate) config: String,
    pub(crate) shown: snapper::Shown,
    pub(crate) subvolume: PathBuf,
    pub(crate) btrfs: bool,
    pub(crate) filter: Option<Class>,
    /// Only what changed is listed
    pub(crate) filtering: bool,
    /// The comparison, if it was already read
    pub(crate) known: Option<Arc<Tree>>,
}

impl Wanted {
    /// The items, and the comparison if it had to be read.
    pub(crate) async fn read(&self, proxy: &SnapperProxy<'static>, path: &Path) -> (Result<Vec<Item>, String>, Option<Arc<Tree>>) {
        let Wanted { number, config, shown, subvolume, btrfs, filter, filtering, known } = self;
        let entries = read_snapshot(proxy, config, shown, *btrfs, *number, path.to_owned()).await;
        let mut read = None;
        let tree = match (*filtering, known) {
            (false, _) => Ok(None),
            (true, Some(tree)) => Ok(Some(tree.clone())),
            (true, None) => snapper::compare(proxy, config, shown, [*number, 0], |_| {}).await
                .map(|tree| Some(Arc::new(tree))).map_err(|e| snapper::describe_error(&e)),
        };
        let absent = || tr("This folder does not exist in this snapshot").to_owned();
        let result = match (entries, tree) {
            (Err(e), _) | (_, Err(e)) => Err(e),
            (Ok(entries), Ok(None)) => entries.map(|e| e.into_iter().map(Item::plain).collect()).ok_or_else(absent),
            (Ok(entries), Ok(Some(tree))) => {
                read = Some(tree.clone());
                // It may have been created later. Not if it could not be read for another reason:
                // everything would look new
                let created = || tree.find(&canonical(path)).and_then(|i| tree.node(i).status)
                    .is_some_and(|s| s & snapper::CREATED != 0);
                match entries.or_else(|| created().then(Vec::new)) {
                    Some(entries) => {
                        let filter = *filter;
                        let (subvolume, path) = (subvolume.clone(), path.to_owned());
                        gio::spawn_blocking(move || only_changes(entries, &tree, &subvolume, &path, filter)).await
                            .map_err(|_| tr("Could not read the snapshot").to_owned())
                    }
                    None => Err(absent()),
                }
            }
        };
        (result, read)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Directory,
    File,
    Other,
}

impl Kind {
    pub(crate) fn is_dir(self) -> bool {
        self == Self::Directory
    }
    pub(crate) fn is_file(self) -> bool {
        self == Self::File
    }
}

pub(crate) async fn privileged_directory(path: &Path) -> Result<Option<Vec<(OsString, Kind)>>, String> {
    use std::os::unix::ffi::OsStringExt;
    let mut entries = Vec::new();
    let answer = crate::admin::request("directory", &[path], |line| {
        if let Some((&tag, name)) = line.split_first() {
            if name.is_empty() || name.contains(&b'/') || matches!(name, b"." | b"..") {
                return;
            }
            let kind = match tag {
                b'd' => Kind::Directory,
                b'f' => Kind::File,
                _ => Kind::Other,
            };
            entries.push((OsString::from_vec(name.to_vec()), kind));
        }
    })
    .await;
    match answer {
        // ENOENT
        Err(e) if e.starts_with("[Errno 2]") => return Ok(None),
        Err(e) => return Err(crate::privileged::display_error(&e).to_owned()),
        Ok(_) => {}
    }
    entries.sort_by(|a, b| b.1.is_dir().cmp(&a.1.is_dir()).then_with(|| a.0.cmp(&b.0)));
    Ok(Some(entries))
}

/// The contents of a folder. `None`: the snapshot does not have it.
pub(crate) async fn read_snapshot(
    proxy: &SnapperProxy<'static>,
    config: &str,
    shown: &snapper::Shown,
    btrfs: bool,
    number: u32,
    path: PathBuf,
) -> Result<Option<Vec<(OsString, Kind)>>, String> {
    let needs_mount = number != 0 && !btrfs;
    let base = if !needs_mount {
        PathBuf::from(&shown.subvolume)
    } else {
        PathBuf::from(
            snapper::mount(proxy, config, shown, number, false)
                .await
                .map_err(|error| snapper::describe_error(&error))?,
        )
    };
    let actual = if btrfs && number != 0 {
        base.join(format!(".snapshots/{number}/snapshot"))
            .join(&path)
    } else {
        base.join(&path)
    };
    let result = gio::spawn_blocking(move || {
        if btrfs && number != 0 {
            read_btrfs_folder(&base, number, &path)
        } else {
            read_folder(&base, &path)
        }
    })
    .await;
    let result = match result {
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            privileged_directory(&actual).await
        }
        Ok(Ok(entries)) => Ok(Some(entries)),
        Ok(Err(error)) if number != 0 && error.kind() == std::io::ErrorKind::NotFound => {
            Ok(None)
        }
        Ok(Err(error)) => Err(crate::trf!("Could not open folder: {error}", error = error)),
        Err(_) => Err(tr("Could not read the snapshot").to_owned()),
    };
    if needs_mount {
        crate::mounting::release(proxy, config, vec![number]).await;
    }
    // On Btrfs it was read by its number: it may be that of another one by now
    let same = async { shown.only(&[number])?.check(proxy, config).await };
    same.await.map_err(|e| snapper::describe_error(&e))?;
    result
}

pub(crate) fn read_btrfs_folder(
    base: &Path,
    number: u32,
    path: &Path,
) -> std::io::Result<Vec<(OsString, Kind)>> {
    if path.is_absolute() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let relative = PathBuf::from(format!(".snapshots/{number}/snapshot")).join(path);
    read_folder(base, &relative)
}

pub(crate) fn read_folder(base: &Path, path: &Path) -> std::io::Result<Vec<(OsString, Kind)>> {
    // Refuse symlink components, including when matching a folder from another snapshot.
    if !base.is_absolute() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let mut folder = base.to_owned();
    for component in path.components() {
        let std::path::Component::Normal(name) = component else {
            return Err(std::io::ErrorKind::InvalidInput.into());
        };
        folder.push(name);
        if !folder.symlink_metadata()?.is_dir() {
            return Err(std::io::ErrorKind::NotFound.into());
        }
    }
    let mut entries = std::fs::read_dir(folder)?
        .map(|entry| {
            let entry = entry?;
            let kind = entry.file_type()?;
            Ok((
                entry.file_name(),
                if kind.is_dir() {
                    Kind::Directory
                } else if kind.is_file() {
                    Kind::File
                } else {
                    Kind::Other
                },
            ))
        })
        .collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by(|(left, left_dir), (right, right_dir)| {
        right_dir
            .is_dir()
            .cmp(&left_dir.is_dir())
            .then_with(|| left.cmp(right))
    });
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;

    #[test]
    fn failed_match_names_the_destination_and_path() {
        let path = Path::new("one/<two>");
        for n in [0, 42, 43] {
            let message = match_failure(n, path, "reason");
            assert!(message.contains("/one/<two>"));
            assert!(message.ends_with("reason"));
            if n > 0 {
                assert!(message.contains(&format!("#{n}")));
            }
        }
    }

    #[test]
    fn changes_include_what_was_created_later() {
        use crate::snapper::{CREATED, DELETED};
        let mut tree = Tree::new();
        for (path, status) in [("/etc/new", CREATED), ("/etc/gone", DELETED), ("/etc/a", 8), ("/etc/dir/x", 8), ("/other", 8)] {
            tree.insert(path, status);
        }
        let folder = || [("gone", Kind::File), ("a", Kind::File), ("same", Kind::File), ("dir", Kind::Directory)]
            .map(|(n, k)| (OsString::from(n), k)).to_vec();
        let show = |filter| only_changes(folder(), &tree, Path::new("/nonexistent"), Path::new("etc"), filter)
            .into_iter().map(|i| (i.name.into_string().unwrap(), i.missing)).collect::<Vec<_>>();
        let item = |n: &str, missing| (n.to_owned(), missing);
        assert_eq!(show(None), [item("dir", false), item("a", false), item("gone", false), item("new", true)]);
        assert_eq!(show(Some(Class::Created)), [item("new", true)]);
        assert_eq!(show(Some(Class::Modified)), [item("dir", false), item("a", false)]);
        assert!(only_changes(folder(), &tree, Path::new("/nonexistent"), Path::new("usr"), None).is_empty());
    }

    #[test]
    fn folder_listing_preserves_names_and_stays_inside_snapshot() {
        let root =
            std::env::temp_dir().join(format!("checkpoints-multicompare-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        struct RemoveDirectory(PathBuf);
        impl Drop for RemoveDirectory {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = RemoveDirectory(root.clone());

        std::fs::create_dir(root.join("folder")).unwrap();
        let raw_name = OsString::from_vec(b"file-\xff".to_vec());
        std::fs::write(root.join("folder").join(&raw_name), b"").unwrap();
        std::os::unix::fs::symlink("folder", root.join("link")).unwrap();

        let entries = read_folder(&root, Path::new("")).unwrap();
        assert_eq!(entries[0].0, "folder");
        assert!(entries[0].1.is_dir());
        assert_eq!(entries[1].0, "link");
        assert!(!entries[1].1.is_dir());
        assert_eq!(
            read_folder(&root, Path::new("folder")).unwrap()[0].0,
            raw_name
        );
        for path in ["missing", "link"] {
            assert_eq!(
                read_folder(&root, Path::new(path)).unwrap_err().kind(),
                std::io::ErrorKind::NotFound
            );
        }
        assert_eq!(
            read_folder(&root, Path::new("..")).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
        let snapshot = root.join("folder/.snapshots/42/snapshot");
        std::fs::create_dir_all(snapshot.join("folder")).unwrap();
        assert_eq!(
            read_btrfs_folder(&root.join("folder"), 42, Path::new("")).unwrap()[0].0,
            "folder"
        );
        assert!(read_btrfs_folder(&root.join("folder"), 42, Path::new("/")).is_err());
        assert!(read_btrfs_folder(&root.join("folder"), 42, Path::new("..")).is_err());
    }
}
