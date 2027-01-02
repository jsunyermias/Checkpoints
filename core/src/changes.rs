//! Directory tree built from snapper's list of changes,
//! to browse it folder by folder as in Back In Time.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

#[cfg(test)]
use crate::snapper::FileChange;
use crate::snapper::{CREATED, DELETED};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    Created,
    Deleted,
    Modified,
}

impl Class {
    pub fn of(status: u32) -> Self {
        if status & CREATED != 0 {
            Class::Created
        } else if status & DELETED != 0 {
            Class::Deleted
        } else {
            Class::Modified
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "created" => Some(Class::Created),
            "deleted" => Some(Class::Deleted),
            "modified" => Some(Class::Modified),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Class::Created => crate::i18n::tr("New"),
            Class::Deleted => crate::i18n::tr("Deleted"),
            Class::Modified => crate::i18n::tr("Modified"),
        }
    }

    /// libadwaita CSS class for the color.
    pub fn css(self) -> &'static str {
        match self {
            Class::Created => "success",
            Class::Deleted => "error",
            Class::Modified => "warning",
        }
    }
}

/// Changes *inside* a folder (not counting the folder itself).
#[derive(Clone, Copy, Default, Debug)]
pub struct Counts {
    pub created: u32,
    pub deleted: u32,
    pub modified: u32,
}

impl Counts {
    fn add(&mut self, c: Class) {
        match c {
            Class::Created => self.created += 1,
            Class::Deleted => self.deleted += 1,
            Class::Modified => self.modified += 1,
        }
    }

    pub fn get(&self, c: Class) -> u32 {
        match c {
            Class::Created => self.created,
            Class::Deleted => self.deleted,
            Class::Modified => self.modified,
        }
    }

    pub fn total(&self) -> u32 {
        self.created + self.deleted + self.modified
    }

    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.created > 0 {
            parts.push(crate::trnf!("{n} new item", "{n} new items", self.created, n = self.created));
        }
        if self.modified > 0 {
            parts.push(crate::trnf!("{n} modified item", "{n} modified items", self.modified, n = self.modified));
        }
        if self.deleted > 0 {
            parts.push(crate::trnf!("{n} deleted item", "{n} deleted items", self.deleted, n = self.deleted));
        }
        parts.join(" · ")
    }
}

pub struct Node {
    pub path: String,
    pub status: Option<u32>,
    pub children: BTreeMap<String, usize>,
    pub counts: Counts,
}

pub struct Tree {
    nodes: Vec<Node>,
    pub total: usize,
    /// The snapshots that were compared.
    pub shown: crate::snapper::Shown,
}

fn components(path: &str) -> impl Iterator<Item = &str> {
    path.split('/').filter(|c| !c.is_empty())
}

// ── Name encoding ───────────────────────────────────────────────────
//
// Snapper sends names over D-Bus as UTF-8; anything that is not goes as “\x??”
// and the backslash as “\\”. Over the GetFilesByPipe pipe it also
// escapes spaces and line breaks. Inside the app paths are stored
// in a lossless canonical form: UTF-8 as is, “\” doubled and non-UTF-8
// bytes as “\x??”. It is decoded to bytes only to touch the disk or
// pass arguments, and to text (lossily) only for display.

/// Undoes snapper's escaping (or the canonical one) and returns the real bytes.
pub fn unescape(s: &str) -> Vec<u8> {
    unescape_bytes(s.as_bytes())
}

/// The same from the pipe, where the bytes that are not UTF-8 may come as they are.
pub fn unescape_bytes(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            if b[i + 1] == b'\\' {
                out.push(b'\\');
                i += 2;
                continue;
            }
            // The two digits are read as bytes: slicing the &str there could
            // land in the middle of a UTF-8 character and crash the application.
            if b[i + 1] == b'x' && i + 3 < b.len() {
                let hex = |c: u8| (c as char).to_digit(16);
                if let (Some(h), Some(l)) = (hex(b[i + 2]), hex(b[i + 3])) {
                    out.push((h * 16 + l) as u8);
                    i += 4;
                    continue;
                }
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// Canonical form from the real bytes.
pub fn escape(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            if c == '\\' {
                out.push_str("\\\\");
            } else {
                out.push(c);
            }
        }
        for b in chunk.invalid() {
            out.push_str(&format!("\\x{b:02x}"));
        }
    }
    out
}

/// Normalizes a name received from snapper (D-Bus or pipe).
pub fn canonical(snapper_name: &str) -> String {
    if !snapper_name.contains('\\') {
        return snapper_name.to_owned();
    }
    escape(&unescape(snapper_name))
}

/// Text for display (non-UTF-8 bytes come out as “�”).
pub fn display(path: &str) -> String {
    String::from_utf8_lossy(&unescape(path)).into_owned()
}

/// In one line, and different for each name: `\\`, `\xff` and `\n` for what cannot be shown as it is.
pub fn exact(path: &str) -> String {
    let mut out = String::new();
    for c in path.chars() {
        if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

/// Like [`display`], but flags names that are not valid UTF-8 (as
/// Nautilus does): “caf� (invalid encoding)”. For titles and names.
pub fn display_marked(path: &str) -> String {
    let bytes = unescape(path);
    match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => crate::trf!("{arg0} (invalid encoding)", arg0 = String::from_utf8_lossy(e.as_bytes())),
    }
}


/// Real path on disk: mount point of a version + canonical path.
pub fn join(base: &str, path: &str) -> PathBuf {
    let mut bytes = base.trim_end_matches('/').as_bytes().to_vec();
    if path.is_empty() {
        bytes.push(b'/');
    } else {
        bytes.extend(unescape(path));
    }
    PathBuf::from(OsStr::from_bytes(&bytes))
}

/// Mount points of the two compared versions. They are kept separate
/// so that, if one is missing, the other does not take its place.
#[derive(Clone, Debug, Default)]
pub struct Bases {
    pub new: Option<String>,
    pub old: Option<String>,
    /// Snapshots that are not kept mounted (LVM): the changed paths, read once.
    pub cache: Option<std::sync::Arc<MetaCache>>,
}

/// Type and size of a path in one version.
#[derive(Clone, Copy, Debug)]
pub struct Meta {
    pub is_dir: bool,
    pub is_link: bool,
    pub len: u64,
}

impl Meta {
    fn of(m: &std::fs::Metadata) -> Self {
        Meta { is_dir: m.is_dir(), is_link: m.is_symlink(), len: m.len() }
    }
}

/// `[new, old]` of every changed path.
pub type MetaCache = std::collections::HashMap<String, [Option<Meta>; 2]>;

/// Reads type and size of every changed path in both versions, so the
/// comparison can be shown without keeping the snapshots mounted.
pub fn read_cache(tree: &Tree, bases: &Bases) -> MetaCache {
    let meta = |base: &Option<String>, path: &str| {
        std::fs::symlink_metadata(join(base.as_ref()?, path)).ok().map(|m| Meta::of(&m))
    };
    tree.nodes
        .iter()
        .skip(1)
        .filter(|n| n.status.is_some())
        .map(|n| (n.path.clone(), [meta(&bases.new, &n.path), meta(&bases.old, &n.path)]))
        .collect()
}

impl Bases {
    fn all(&self) -> Vec<String> {
        self.new.iter().chain(self.old.iter()).cloned().collect()
    }
}

impl Default for Tree {
    fn default() -> Self {
        Self::new()
    }
}

impl Tree {
    #[cfg(test)]
    pub fn build(list: &[FileChange]) -> Self {
        let mut tree = Self::new();
        for f in list {
            tree.insert(&f.name, f.status);
        }
        tree
    }

    pub fn new() -> Self {
        let nodes = vec![Node {
            path: "/".into(),
            status: None,
            children: BTreeMap::new(),
            counts: Counts::default(),
        }];
        Tree { nodes, total: 0, shown: Default::default() }
    }

    pub fn insert(&mut self, name: &str, status: u32) {
        let nodes = &mut self.nodes;
        let class = Class::of(status);
        let mut cur = 0;
        for comp in components(name) {
            nodes[cur].counts.add(class);
            cur = match nodes[cur].children.get(comp) {
                Some(&i) => i,
                None => {
                    let i = nodes.len();
                    let parent = if cur == 0 { "" } else { nodes[cur].path.as_str() };
                    let path = format!("{parent}/{comp}");
                    nodes.push(Node {
                        path,
                        status: None,
                        children: BTreeMap::new(),
                        counts: Counts::default(),
                    });
                    nodes[cur].children.insert(comp.to_string(), i);
                    i
                }
            };
        }
        // Two that end up as one would not add up to what snapper announced
        if nodes[cur].status.replace(status).is_none() {
            self.total += 1;
        }
    }

    pub fn find(&self, path: &str) -> Option<usize> {
        let mut cur = 0;
        for comp in components(path) {
            cur = *self.nodes[cur].children.get(comp)?;
        }
        Some(cur)
    }

    pub fn node(&self, i: usize) -> &Node {
        &self.nodes[i]
    }

    pub fn matches(&self, i: usize, filter: Option<Class>) -> bool {
        let n = &self.nodes[i];
        match filter {
            None => true,
            Some(c) => n.status.map(Class::of) == Some(c) || n.counts.get(c) > 0,
        }
    }

    /// Goes down through folders without changes of their own that have only one child
    /// (e.g. from “/” straight to “/etc” if everything changed there).
    pub fn start_path(&self) -> String {
        let mut i = 0;
        loop {
            let n = &self.nodes[i];
            if n.children.len() == 1 {
                let &c = n.children.values().next().unwrap();
                if self.nodes[c].status.is_none() && !self.nodes[c].children.is_empty() {
                    i = c;
                    continue;
                }
            }
            return n.path.clone();
        }
    }

    /// Paths with changes in `path` and below (that pass the filter).
    pub fn changed_under(&self, path: &str, filter: Option<Class>) -> Vec<String> {
        let Some(start) = self.find(path) else { return Vec::new() };
        let mut out = Vec::new();
        let mut stack = vec![start];
        while let Some(i) = stack.pop() {
            let n = &self.nodes[i];
            if let Some(s) = n.status {
                if filter.is_none_or(|c| Class::of(s) == c) {
                    out.push(n.path.clone());
                }
            }
            stack.extend(n.children.values().copied());
        }
        out.sort();
        out
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_link: bool,
    /// Size in the old and the new version (files only).
    pub size_old: Option<u64>,
    pub size_new: Option<u64>,
    pub status: Option<u32>,
    pub counts: Counts,
    /// Search results show the containing folder.
    pub show_parent: bool,
}

impl Entry {
    /// It changed itself or, in a folder, something inside did.
    pub fn changed(&self) -> bool {
        self.status.is_some() || self.counts.total() > 0
    }
}

/// When something changed, from what the files say of themselves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// Last change of its contents or attributes (seconds)
    At(i64),
    /// Nothing records a deletion, but it cannot be later than the last change
    /// of the folder it was in (the closest one that still exists)
    NoLaterThan(i64),
    /// The version cannot be read
    Unknown,
}

/// `entries` from the oldest change to the newest, and those without a date at
/// the end. `new` is the mount point of the new version. Reads the disk.
pub fn chronological(entries: Vec<Entry>, new: Option<&str>) -> Vec<(Entry, When)> {
    use std::os::unix::fs::MetadataExt;
    // (seconds, nanoseconds) and whether it is that of the entry itself
    let read = |path: &str| -> Option<((i64, i64), bool)> {
        let (base, mut path, mut own) = (new?, path, true);
        loop {
            match std::fs::symlink_metadata(join(base, path)) {
                Ok(m) => return Some(((m.ctime(), m.ctime_nsec()), own)),
                Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {
                    path = path.rsplit_once('/').map(|(parent, _)| parent).filter(|_| !path.is_empty())?;
                    own = false;
                }
                Err(_) => return None,
            }
        }
    };
    let mut dated: Vec<_> = entries.into_iter().map(|e| (read(&e.path), e)).collect();
    dated.sort_by(|(x, a), (y, b)| {
        let key = |t: &Option<((i64, i64), bool)>| t.map(|(t, _)| t);
        (x.is_none(), key(x), &a.path).cmp(&(y.is_none(), key(y), &b.path))
    });
    dated
        .into_iter()
        .map(|(time, e)| {
            let when = match time {
                Some(((s, _), true)) => When::At(s),
                Some(((s, _), false)) => When::NoLaterThan(s),
                None => When::Unknown,
            };
            (e, when)
        })
        .collect()
}

// One query per version for type, link and size.
fn read_metadata(entries: &mut [Entry], bases: &Bases) {
    for entry in entries.iter_mut().filter(|e| !e.is_dir) {
        let metadata = |base: &Option<String>| {
            std::fs::symlink_metadata(join(base.as_ref()?, &entry.path)).ok().map(|m| Meta::of(&m))
        };
        let [new, old] = match bases.cache.as_ref().and_then(|c| c.get(&entry.path)) {
            Some(cached) => *cached,
            None => [metadata(&bases.new), metadata(&bases.old)],
        };
        if entry.status.is_some() {
            entry.is_dir = new.iter().chain(&old).any(|m| m.is_dir);
            entry.is_link = new.iter().chain(&old).any(|m| m.is_link);
        }
        if !entry.is_dir {
            entry.size_new = new.filter(|m| !m.is_dir).map(|m| m.len);
            entry.size_old = old.filter(|m| !m.is_dir).map(|m| m.len);
        }
    }
}

/// Contents of the folder `path`. `bases` are the mount points of the
/// two versions (the newest first); they are used to know whether something is a
/// folder and, with `show_unchanged`, to also list what did not change.
pub fn list_dir(
    tree: &Tree,
    path: &str,
    filter: Option<Class>,
    show_unchanged: bool,
    bases_by_version: &Bases,
) -> (Vec<Entry>, Option<String>) {
    // A typed path must not descend through a symlink in either version.
    let mut checked = bases_by_version.clone();
    if path != "/" {
        for base in [&mut checked.old, &mut checked.new] {
            let Some(root) = base.as_ref() else { continue };
            let mut dir = PathBuf::from(root);
            for name in path.split('/').filter(|part| !part.is_empty()) {
                dir.push(OsStr::from_bytes(&unescape(name)));
                if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                    *base = None;
                    break;
                }
            }
        }
    }
    let bases = &checked.all();
    let mut entries: Vec<Entry> = Vec::new();
    let child_path = |name: &str| {
        if path == "/" { format!("/{name}") } else { format!("{path}/{name}") }
    };

    if let Some(i) = tree.find(path) {
        for (name, &ci) in &tree.node(i).children {
            if !tree.matches(ci, filter) {
                continue;
            }
            let n = tree.node(ci);
            entries.push(Entry {
                name: name.clone(),
                path: n.path.clone(),
                is_dir: !n.children.is_empty(),
                is_link: false,
                size_old: None,
                size_new: None,
                status: n.status,
                counts: n.counts,
                show_parent: false,
            });
        }
    }

    let mut warning = None;
    if show_unchanged && filter.is_none() {
        let mut seen: std::collections::HashSet<String> = entries.iter().map(|e| e.name.clone()).collect();
        let mut read_any = false;
        for base in bases {
            let Ok(rd) = std::fs::read_dir(join(base, path)) else { continue };
            read_any = true;
            for de in rd.flatten() {
                let name = escape(de.file_name().as_bytes());
                if !seen.insert(name.clone()) {
                    continue;
                }
                entries.push(Entry {
                    path: child_path(&name),
                    name,
                    is_dir: de.file_type().is_ok_and(|t| t.is_dir()),
                    is_link: de.file_type().is_ok_and(|t| t.is_symlink()),
                    size_old: None,
                    size_new: None,
                    status: None,
                    counts: Counts::default(),
                    show_parent: false,
                });
            }
        }
        if !read_any {
            warning = Some(
                crate::i18n::tr("Cannot read snapshot contents: enable “Grant access to the .snapshots folder” (SYNC_ACL)").into(),
            );
        }
    }

    read_metadata(&mut entries, &checked);
    entries.sort_by_cached_key(|e| (!e.is_dir, display(&e.name).to_lowercase()));
    (entries, warning)
}

/// Searches the full paths with changes (case-insensitive),
/// so “ssh/” finds everything that changed inside an ssh folder.
/// Also returns how many match in total (may be more than `limit`).
pub fn search(
    tree: &Tree,
    query: &str,
    filter: Option<Class>,
    bases_by_version: &Bases,
    limit: usize,
) -> (Vec<Entry>, usize) {
    let q = query.to_lowercase();
    let matching: Vec<&Node> = tree
        .nodes
        .iter()
        .skip(1)
        .filter(|n| {
            n.status.is_some_and(|s| filter.is_none_or(|c| Class::of(s) == c))
                && display(&n.path).to_lowercase().contains(&q)
        })
        .collect();
    let total = matching.len();
    let mut out: Vec<Entry> = matching
        .into_iter()
        .take(limit)
        .map(|n| Entry {
            name: n.path.rsplit('/').next().unwrap_or("").to_string(),
            path: n.path.clone(),
            is_dir: !n.children.is_empty(),
            is_link: false,
            size_old: None,
            size_new: None,
            status: n.status,
            counts: n.counts,
            show_parent: true,
        })
        .collect();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    read_metadata(&mut out, bases_by_version);
    (out, total)
}

/// All changes in a flat list sorted by path (the snapshot's
/// “changelog”). Does not touch the disk: it comes entirely from the tree.
pub fn all_changes(tree: &Tree, filter: Option<Class>) -> Vec<Entry> {
    tree.changed_under("/", filter)
        .into_iter()
        .filter_map(|path| tree.find(&path).map(|i| (path, tree.node(i))))
        .map(|(path, n)| Entry {
            name: path.clone(),
            path,
            is_dir: !n.children.is_empty(),
            is_link: false,
            size_old: None,
            size_new: None,
            status: n.status,
            counts: n.counts,
            show_parent: false,
        })
        .collect()
}

/// Keeps paths relative to the root of an explorer, including after decoding byte escapes.
pub fn edited_path(current: &Path, text: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    use std::path::Component;
    let bytes = unescape(text);
    if bytes.is_empty() || bytes.contains(&0) {
        return None;
    }
    let input = PathBuf::from(std::ffi::OsString::from_vec(bytes));
    let mut result = current.to_owned();
    for component in input.components() {
        match component {
            Component::RootDir => result.clear(),
            Component::Normal(name) => result.push(name),
            Component::CurDir => (),
            Component::ParentDir => {
                result.pop();
            }
            Component::Prefix(_) => return None,
        }
    }
    Some(result)
}

/// The canonical form of a path relative to that root.
pub fn canonical_path(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    escape(Path::new("/").join(path).as_os_str().as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fc(name: &str, status: u32) -> FileChange {
        FileChange { name: name.into(), status }
    }

    #[test]
    fn listing_reads_both_versions_and_keeps_links() {
        let root = std::env::temp_dir().join(format!("snap-list-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let old = root.join("old");
        let new = root.join("new");
        std::fs::create_dir(&old).unwrap();
        std::fs::create_dir(&new).unwrap();
        std::fs::create_dir(new.join("folder")).unwrap();
        std::fs::write(old.join("file"), b"a").unwrap();
        std::fs::write(new.join("file"), b"abc").unwrap();
        std::os::unix::fs::symlink("file", old.join("link")).unwrap();
        let bases = Bases {
            old: Some(old.to_string_lossy().into_owned()),
            new: Some(new.to_string_lossy().into_owned()),
            cache: None,
        };
        let tree = Tree::build(&[fc("/file", 8), fc("/folder", CREATED), fc("/link", DELETED)]);
        for base in [&old, &new] {
            std::fs::write(base.join("unchanged"), b"same").unwrap();
        }
        std::os::unix::fs::symlink(&new, old.join("redirect")).unwrap();
        assert!(list_dir(&tree, "/redirect", None, true, &bases).0.is_empty());
        std::fs::remove_file(old.join("redirect")).unwrap();
        let (rows, warning) = list_dir(&tree, "/", None, false, &bases);
        let (all, _) = list_dir(&tree, "/", None, true, &bases);
        let (filtered, _) = list_dir(&tree, "/", Some(Class::Modified), true, &bases);
        assert_eq!(all.len(), rows.len() + 1);
        assert!(all.iter().any(|e| e.name == "unchanged" && e.status.is_none()));
        assert_eq!(filtered.len(), 1);
        assert_eq!(all_changes(&tree, None).len(), rows.len());
        // Read once, then listed without access to the versions (LVM, unmounted)
        let cached = Bases { cache: Some(std::sync::Arc::new(read_cache(&tree, &bases))), ..bases.clone() };
        std::fs::remove_dir_all(root).unwrap();
        let (from_cache, _) = list_dir(&tree, "/", None, false, &cached);
        let shape = |v: &[Entry]| v.iter().map(|e| (e.name.clone(), e.is_dir, e.is_link, e.size_old, e.size_new)).collect::<Vec<_>>();
        assert_eq!(shape(&from_cache), shape(&rows));
        assert!(warning.is_none());
        assert!(rows[0].is_dir);
        assert_eq!((rows[1].size_old, rows[1].size_new), (Some(1), Some(3)));
        assert!(rows[2].is_link);
        assert_eq!(rows[2].size_new, None);
    }

    #[test]
    fn changes_in_the_order_they_were_made() {
        let root = std::env::temp_dir().join(format!("checkpoints-when-{}", std::process::id()));
        std::fs::create_dir_all(root.join("dir")).unwrap();
        let pause = || std::thread::sleep(std::time::Duration::from_millis(20));
        for name in ["z-first", "a-second"] {
            std::fs::write(root.join(name), "").unwrap();
            pause();
        }
        // Something was deleted in here last of all
        std::fs::write(root.join("dir/gone"), "").unwrap();
        std::fs::remove_file(root.join("dir/gone")).unwrap();
        let tree = Tree::build(&[
            fc("/a-second", CREATED), fc("/z-first", 8), fc("/dir/gone", DELETED), fc("/dir/old/deep", DELETED),
        ]);
        let list = chronological(all_changes(&tree, None), root.to_str());
        let paths: Vec<_> = list.iter().map(|(e, _)| e.path.as_str()).collect();
        assert_eq!(paths, ["/z-first", "/a-second", "/dir/gone", "/dir/old/deep"]);
        assert!(matches!(list[0].1, When::At(_)));
        assert!(matches!(list[2].1, When::NoLaterThan(_)));
        // The folder it was in is gone too: that of the closest one left
        assert_eq!(list[2].1, list[3].1);
        std::fs::remove_dir_all(&root).unwrap();
        let list = chronological(all_changes(&tree, None), None);
        assert!(list.iter().all(|(_, when)| *when == When::Unknown));
        assert_eq!(list[0].0.path, "/a-second");
    }

    #[test]
    fn tree_counts_and_navigation() {
        let t = Tree::build(&[
            fc("/etc/default/grub", 8),
            fc("/etc/new.conf", CREATED),
            fc("/usr/lib/old.so", DELETED),
        ]);
        let root = t.node(0);
        assert_eq!(root.counts.total(), 3);
        let etc = t.find("/etc").unwrap();
        assert_eq!(t.node(etc).counts.created, 1);
        assert_eq!(t.node(etc).counts.modified, 1);
        assert!(t.node(etc).status.is_none());
        assert_eq!(t.start_path(), "/");

        let (e, _) = list_dir(&t, "/etc", None, false, &Bases::default());
        assert_eq!(e.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["default", "new.conf"]);
        assert!(e[0].is_dir);

        let (e, _) = list_dir(&t, "/", Some(Class::Deleted), false, &Bases::default());
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].name, "usr");

        assert_eq!(t.changed_under("/etc", None), ["/etc/default/grub", "/etc/new.conf"]);
        assert_eq!(search(&t, "GRUB", None, &Bases::default(), 10).0[0].path, "/etc/default/grub");
        let (some, total) = search(&t, "/", None, &Bases::default(), 1);
        assert_eq!((some.len(), total), (1, 3));
    }

    #[test]
    fn escaping_roundtrip() {
        // Normal UTF-8, backslash and a non-UTF-8 byte (0xff)
        let raw = b"/tmp/caf\xc3\xa9 x\\y\xff";
        let canon = escape(raw);
        assert_eq!(canon, "/tmp/café x\\\\y\\xff");
        assert_eq!(unescape(&canon), raw);
        // Pipe escaping: space as \x20
        assert_eq!(canonical("/tmp/caf\\xc3\\xa9\\x20x\\\\y\\xff"), canon);
        assert_eq!(display(&canon), "/tmp/café x\\y\u{fffd}");
        assert_eq!(display_marked(&canon), "/tmp/café x\\y\u{fffd} (invalid encoding)");
        assert_eq!(display_marked("/tmp/café"), "/tmp/café");
        // Malformed escapes with multibyte characters: they must not crash anything
        assert_eq!(unescape("a\\xé"), "a\\xé".as_bytes());
        assert_eq!(unescape("\\x4"), b"\\x4");
        assert_eq!(join("/.snapshots/2/snapshot/", "/a").as_os_str().as_bytes(), b"/.snapshots/2/snapshot/a");
    }

    #[test]
    fn start_path_descends() {
        let t = Tree::build(&[fc("/etc/a", 8), fc("/etc/b", 8)]);
        assert_eq!(t.start_path(), "/etc");
    }

    #[test]
    fn address_stays_inside_the_panel_root() {
        use std::os::unix::ffi::OsStringExt;
        let base = Path::new("one/two");
        assert_eq!(
            edited_path(base, "/abc//./def").unwrap(),
            Path::new("abc/def")
        );
        assert_eq!(
            edited_path(base, "../three").unwrap(),
            Path::new("one/three")
        );
        assert_eq!(edited_path(base, "../../../../").unwrap(), Path::new(""));
        assert_eq!(edited_path(base, r"/a/\x2e\x2e/b").unwrap(), Path::new("b"));
        assert!(edited_path(base, r"/a\x00b").is_none());
        let raw = PathBuf::from(std::ffi::OsString::from_vec(b"foo/\\x41/\xff".to_vec()));
        assert_eq!(edited_path(base, &canonical_path(&raw)).unwrap(), raw);
    }
}
