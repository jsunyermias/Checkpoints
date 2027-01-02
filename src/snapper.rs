//! D-Bus client for snapperd (service `org.opensuse.Snapper` on the system bus).
//!
//! API reference: `doc/dbus-protocol.txt` in the snapper repository.

use std::collections::HashMap;
use std::os::unix::ffi::OsStringExt;

use serde::{Deserialize, Serialize};
use zbus::proxy;
use zbus::zvariant::Type;

/// `(ssa{ss})`: name, subvolume and attributes of the configuration.
#[derive(Debug, Clone, Deserialize, Serialize, Type)]
pub struct Config {
    pub name: String,
    #[serde(deserialize_with = "text_from_wire")]
    pub subvolume: String,
    #[serde(deserialize_with = "map_from_wire")]
    pub attrs: HashMap<String, String>,
}

impl Config {
    fn fstype(&self) -> &str {
        // Without it snapper takes it as Btrfs
        self.attrs.get("FSTYPE").map_or("btrfs", |f| f.trim())
    }

    pub fn is_btrfs(&self) -> bool {
        self.fstype() == "btrfs"
    }

    /// Its snapshots are separate filesystems, mounted only while they are read.
    pub fn is_lvm(&self) -> bool {
        self.fstype().starts_with("lvm(")
    }
}

// snapperd sends every text with the bytes that are not ASCII as “\xNN” and the backslash as “\\”,
// and expects the backslash in the same way. File names and descriptions are kept like that
// (see `changes`); the rest is only escaped on its way.

/// If it is not UTF-8 it stays as it came.
fn from_wire(text: String) -> String {
    if !text.contains('\\') {
        return text;
    }
    String::from_utf8(crate::changes::unescape(&text)).unwrap_or(text)
}

/// A folder that is not UTF-8 is not used: what it gets does not exist, nor can it.
fn path_from_wire(text: &str) -> String {
    String::from_utf8(crate::changes::unescape(text))
        .unwrap_or_else(|_| format!("/dev/null/{}", text.trim_start_matches('/')))
}

fn text_from_wire<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    String::deserialize(d).map(|t| path_from_wire(&t))
}

fn map_from_wire<'de, D: serde::Deserializer<'de>>(d: D) -> Result<HashMap<String, String>, D::Error> {
    let map = HashMap::<String, String>::deserialize(d)?;
    Ok(map.into_iter().map(|(k, v)| (from_wire(k), from_wire(v))).collect())
}

/// User data or settings, as snapperd expects them.
pub fn to_wire(map: &HashMap<String, String>) -> HashMap<String, String> {
    let escape = |t: &String| crate::changes::escape(t.as_bytes());
    map.iter().map(|(k, v)| (escape(k), escape(v))).collect()
}

pub fn borrowed(map: &HashMap<String, String>) -> HashMap<&str, &str> {
    map.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
}

/// `(uquxussa{ss})`, as snapperd sends it. To do something with it, see [`Snapshot`].
#[derive(Debug, Clone, Deserialize, Type)]
pub struct Row {
    pub number: u32,
    kind: u16,
    pre_number: u32,
    date: i64,
    user: u32,
    description: String,
    cleanup: String,
    #[serde(deserialize_with = "map_from_wire")]
    userdata: HashMap<String, String>,
}

impl Row {
    fn of(self, subvolume: &std::sync::Arc<str>) -> Snapshot {
        let Row { number, kind, pre_number, date, user, description, cleanup, userdata } = self;
        Snapshot { subvolume: subvolume.clone(), number, kind, pre_number, date, user, description, cleanup, userdata }
    }
}

/// A snapshot and the subvolume it is of: the name of its configuration may be given to another one.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub subvolume: std::sync::Arc<str>,
    pub number: u32,
    /// 0 = single, 1 = pre, 2 = post
    pub kind: u16,
    pub pre_number: u32,
    /// time_t
    pub date: i64,
    /// uid
    pub user: u32,
    pub description: String,
    pub cleanup: String,
    pub userdata: HashMap<String, String>,
}

/// Type label of a pre/post pair shown as one entry.
pub fn pair_label() -> &'static str {
    crate::i18n::trc("snapshot type", "Pre/Post")
}

impl Snapshot {
    /// Whether it is the same one, perhaps with other properties: Snapper gives the number of the last
    /// one again after deleting it.
    pub fn is_same(&self, other: &Snapshot) -> bool {
        let key = |s: &Snapshot| (s.number, s.kind, s.pre_number, s.date, s.user);
        key(self) == key(other) && self.subvolume == other.subvolume
    }

    pub fn kind_label(&self) -> &'static str {
        match self.kind {
            1 => crate::i18n::trc("snapshot type", "Pre"),
            2 => crate::i18n::trc("snapshot type", "Post"),
            _ => crate::i18n::tr("Single"),
        }
    }
}

/// `(su)`: path and status mask.
#[derive(Debug, Clone, Deserialize, Serialize, Type)]
pub struct FileChange {
    pub name: String,
    pub status: u32,
}

// Snapper status bits (snapper/File.h)
pub const CREATED: u32 = 1;
pub const DELETED: u32 = 2;
pub const TYPE: u32 = 4;
pub const CONTENT: u32 = 8;
pub const PERMISSIONS: u32 = 16;
pub const OWNER: u32 = 32;
pub const GROUP: u32 = 64;
pub const XATTRS: u32 = 128;
pub const ACL: u32 = 256;

/// “New”, “Deleted” or “Modified · content · permissions…”
pub fn status_details(status: u32) -> String {
    if status & CREATED != 0 {
        return crate::i18n::tr("New").into();
    }
    if status & DELETED != 0 {
        return crate::i18n::tr("Deleted").into();
    }
    let flags = [
        (TYPE, crate::i18n::tr("type")),
        (CONTENT, crate::i18n::tr("content")),
        (PERMISSIONS, crate::i18n::tr("permissions")),
        (OWNER, crate::i18n::tr("owner")),
        (GROUP, crate::i18n::tr("group")),
        (XATTRS, "xattrs"),
        (ACL, "ACL"),
    ];
    let mut parts = vec![crate::i18n::tr("Modified")];
    parts.extend(flags.iter().filter(|(b, _)| status & b != 0).map(|(_, n)| *n));
    parts.join(" · ")
}

#[proxy(
    interface = "org.opensuse.Snapper",
    default_service = "org.opensuse.Snapper",
    default_path = "/org/opensuse/Snapper",
    gen_blocking = false
)]
pub trait Snapper {
    fn list_configs(&self) -> zbus::Result<Vec<Config>>;

    fn get_config(&self, config: &str) -> zbus::Result<Config>;

    fn set_config(&self, config: &str, raw: HashMap<&str, &str>) -> zbus::Result<()>;

    fn delete_config(&self, config: &str) -> zbus::Result<()>;

    fn set_snapshot(
        &self,
        config: &str,
        number: u32,
        description: &str,
        cleanup: &str,
        userdata: HashMap<&str, &str>,
    ) -> zbus::Result<()>;

    fn list_snapshots(&self, config: &str) -> zbus::Result<Vec<Row>>;

    fn get_snapshot(&self, config: &str, number: u32) -> zbus::Result<Row>;

    fn create_single_snapshot(
        &self,
        config: &str,
        description: &str,
        cleanup: &str,
        userdata: HashMap<&str, &str>,
    ) -> zbus::Result<u32>;

    /// Single snapshot, stating where it comes from (0 = current system) and whether it is
    /// read-only. Only in recent snapperd versions.
    #[zbus(name = "CreateSingleSnapshotV2")]
    fn create_single_snapshot_v2(
        &self,
        config: &str,
        parent: u32,
        read_only: bool,
        description: &str,
        cleanup: &str,
        userdata: HashMap<&str, &str>,
    ) -> zbus::Result<u32>;

    fn create_pre_snapshot(
        &self,
        config: &str,
        description: &str,
        cleanup: &str,
        userdata: HashMap<&str, &str>,
    ) -> zbus::Result<u32>;

    fn create_post_snapshot(
        &self,
        config: &str,
        pre_number: u32,
        description: &str,
        cleanup: &str,
        userdata: HashMap<&str, &str>,
    ) -> zbus::Result<u32>;

    fn is_snapshot_read_only(&self, config: &str, number: u32) -> zbus::Result<bool>;

    fn set_snapshot_read_only(&self, config: &str, number: u32, read_only: bool) -> zbus::Result<()>;

    fn delete_snapshots(&self, config: &str, numbers: &[u32]) -> zbus::Result<()>;

    fn lock_config(&self, config: &str) -> zbus::Result<()>;

    fn unlock_config(&self, config: &str) -> zbus::Result<()>;

    fn get_mount_point(&self, config: &str, number: u32) -> zbus::Result<String>;

    fn mount_snapshot(&self, config: &str, number: u32, user_request: bool) -> zbus::Result<String>;

    fn umount_snapshot(&self, config: &str, number: u32, user_request: bool) -> zbus::Result<()>;

    fn create_comparison(&self, config: &str, number1: u32, number2: u32) -> zbus::Result<u32>;

    /// Deprecated in snapper: with many changes it exceeds the maximum D-Bus message size.
    /// Only used if snapperd lacks GetFilesByPipe.
    fn get_files(&self, config: &str, number1: u32, number2: u32) -> zbus::Result<Vec<FileChange>>;

    fn get_files_by_pipe(
        &self,
        config: &str,
        number1: u32,
        number2: u32,
    ) -> zbus::Result<zbus::zvariant::OwnedFd>;

    fn delete_comparison(&self, config: &str, number1: u32, number2: u32) -> zbus::Result<()>;

    /// `snapper setup-quota`: enables Btrfs quotas and sets QGROUP.
    fn setup_quota(&self, config: &str) -> zbus::Result<()>;

    /// Needed before GetUsedSpace (Btrfs with quotas).
    fn calculate_used_space(&self, config: &str) -> zbus::Result<()>;

    /// Space only that snapshot takes (its exclusive qgroup size), as `snapper list` shows.
    fn get_used_space(&self, config: &str, number: u32) -> zbus::Result<u64>;

    /// The snapshot the system will start from, if it is one (0 = the current system).
    fn get_default_snapshot(&self, config: &str) -> zbus::Result<(bool, u32)>;

    /// The snapshot the system is running from, if it is one (0 = the current system).
    fn get_active_snapshot(&self, config: &str) -> zbus::Result<(bool, u32)>;

    /// Waits until the space of the deleted snapshots is free (`delete --sync`).
    fn sync(&self, config: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    fn config_created(&self, config: String) -> zbus::Result<()>;

    #[zbus(signal)]
    fn config_modified(&self, config: String) -> zbus::Result<()>;

    #[zbus(signal)]
    fn config_deleted(&self, config: String) -> zbus::Result<()>;

    #[zbus(signal)]
    fn snapshot_created(&self, config: String, number: u32) -> zbus::Result<()>;

    #[zbus(signal)]
    fn snapshot_modified(&self, config: String, number: u32) -> zbus::Result<()>;

    #[zbus(signal)]
    fn snapshots_deleted(&self, config: String, numbers: Vec<u32>) -> zbus::Result<()>;
}

/// Snapper cleanup algorithms for a snapshot:
/// (value, short label, long label, icon).
/// Without an algorithm, automatic cleanup never deletes it.
pub const CLEANUP_ALGORITHMS: &[(&str, &str, &str, &str)] = &[
    ("", crate::i18n::mark("Keep"), crate::i18n::mark("Keep (no automatic cleanup)"), "view-pin-symbolic"),
    ("number", crate::i18n::mark("By number"), crate::i18n::mark("By number"), "view-list-ordered-symbolic"),
    ("timeline", crate::i18n::mark("Timeline"), crate::i18n::mark("Timeline (timeline)"), "document-open-recent-symbolic"),
    ("empty-pre-post", crate::i18n::mark("If unchanged"), crate::i18n::mark("Unchanged pre/post pair"), "edit-clear-symbolic"),
];

/// User data to edit it, without `important`, which has its own switch.
pub fn editable_userdata(userdata: &HashMap<String, String>) -> Option<String> {
    let mut rest = userdata.clone();
    rest.remove("important");
    format_userdata(&rest)
}

/// User data in snapper's command-line format (`--userdata "key=value,key=value"`).
/// `None` if any of it cannot be written that way (a key with “=” or “,”, or a value with “,”).
pub fn format_userdata(userdata: &HashMap<String, String>) -> Option<String> {
    let mut pairs: Vec<(&String, &String)> = userdata.iter().collect();
    pairs.sort();
    if pairs.iter().any(|(k, v)| k.contains(['=', ',']) || v.contains(',')) {
        return None;
    }
    Some(pairs.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(", "))
}

/// The inverse of [`format_userdata`]. Like snapper: pairs separated by
/// commas, key and value separated by the first “=”, surrounding spaces removed.
/// Error if the “=” is missing or the key is empty.
pub fn parse_userdata(text: &str) -> Result<HashMap<String, String>, String> {
    let mut out = HashMap::new();
    for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let Some((k, v)) = part.split_once('=') else {
            return Err(crate::trf!("“{part}” is not in key=value form", part = part));
        };
        let k = k.trim();
        if k.is_empty() {
            return Err(crate::trf!("“{part}” has no key", part = part));
        }
        out.insert(k.to_string(), v.trim().to_string());
    }
    Ok(out)
}

/// `snapper cleanup ALGORITHM` on a configuration. The cleanup is done by
/// snapper's own client, not by snapperd, so it goes through the command. With
/// `admin`, in the shared session (if the user has no permission on the configuration).
///
/// Only if it still is the one of `subvolume`. It cannot be locked meanwhile: snapper would be locked out.
pub async fn cleanup_now(config: &str, subvolume: &str, cleanup: &Cleanup, admin: bool) -> Result<String, String> {
    let mut args = cleanup.args(config);
    if admin {
        args.insert(0, subvolume.to_owned());
        return crate::admin::request("cleanup", &args, |_| {}).await.map_err(|e| explain(&e));
    }
    let proxy = connect().await.map_err(|e| describe_error(&e))?;
    check_config(&proxy, config, subvolume).await?;
    crate::privileged::run_streaming(&args, false, |_| {}).await
}

/// Whether a configuration still is the one that was shown: while a dialog is open, it may have been
/// deleted and another created with its name.
pub async fn check_config(proxy: &SnapperProxy<'_>, config: &str, subvolume: &str) -> Result<(), String> {
    let list = proxy.list_configs().await.map_err(|e| describe_error(&e))?;
    let same = list.iter().any(|c| c.name == config && c.subvolume == subvolume);
    if same { Ok(()) } else { Err(explain("refused\0changed")) }
}

/// `snapper setup-quota`, only if it still is the one of `subvolume`.
pub async fn setup_quota(config: &str, subvolume: &str) -> Result<(), String> {
    let (proxy, _held) = hold(config).await?;
    check_config(&proxy, config, subvolume).await?;
    proxy.setup_quota(config).await.map_err(|e| describe_error(&e))
}

/// What `snapper cleanup` is asked for.
#[derive(Clone, Default)]
pub struct Cleanup {
    /// An algorithm, or “all”
    pub algorithm: String,
    /// Stops once there is this much free space, in GiB
    pub free_space: Option<u32>,
    /// All the configurations on the filesystem of this path
    pub path: Option<String>,
}

impl Cleanup {
    fn args(&self, config: &str) -> Vec<String> {
        let mut args = ["snapper", "-c", config, "cleanup"].map(String::from).to_vec();
        if let Some(path) = &self.path {
            args.extend(["--path".into(), path.clone()]);
        }
        if let Some(gib) = self.free_space {
            args.extend(["--free-space".into(), format!("{gib}GiB")]);
        }
        args.push(self.algorithm.clone());
        args
    }
}

/// Which snapshots the system starts from (`None`: not a snapshot, or unknown).
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Boot {
    pub active: Option<u32>,
    pub default: Option<u32>,
}

/// Only for “/” on Btrfs, as only there can the system start from a snapshot.
pub async fn boot(proxy: &SnapperProxy<'_>, config: &Config) -> Boot {
    if !starts_system(config) {
        return Boot::default();
    }
    let valid = |r: zbus::Result<(bool, u32)>| r.ok().filter(|(valid, _)| *valid).map(|(_, n)| n);
    Boot {
        active: valid(proxy.get_active_snapshot(&config.name).await),
        default: valid(proxy.get_default_snapshot(&config.name).await),
    }
}

pub fn starts_system(config: &Config) -> bool {
    config.subvolume == "/" && config.is_btrfs()
}

/// The kernel is told which subvolume to start from: Btrfs's default does not count.
pub fn fixed_subvolume() -> bool {
    std::fs::read_to_string("/proc/cmdline").is_ok_and(|line| has_fixed_subvolume(&line))
}

fn has_fixed_subvolume(cmdline: &str) -> bool {
    cmdline
        .split_whitespace()
        .filter_map(|arg| arg.strip_prefix("rootflags="))
        .flat_map(|flags| flags.split(','))
        .any(|flag| flag.starts_with("subvol=") || flag.starts_with("subvolid="))
}

/// `snapper modify --default`: snapperd does not offer it, so it needs an administrator.
pub async fn set_default(config: &str, shown: &Snapshot) -> Result<(), String> {
    let only = Shown::new(&shown.subvolume, false, [shown.clone()]);
    let mut args = only.for_helper("run");
    args.extend(["snapper", "-c", config, "modify", "--default", &shown.number.to_string()].map(Into::into));
    crate::admin::request("shown", &args, |_| {}).await.map(|_| ()).map_err(|e| explain(&e))
}

/// `snapper create --command`: a snapshot before the command and another after it. The
/// command runs as the user, never as an administrator.
pub async fn create_around(
    config: &str, command: &str, description: &str, cleanup: &str, userdata: &HashMap<String, String>, on_line: impl FnMut(&[u8]),
) -> Result<String, String> {
    let mut args = ["snapper", "-c", config, "create", "--command", command,
        "--description", description, "--cleanup-algorithm", cleanup].map(String::from).to_vec();
    if !userdata.is_empty() {
        let mut pairs: Vec<String> = userdata.iter().map(|(k, v)| format!("{k}={v}")).collect();
        pairs.sort();
        args.extend(["--userdata".into(), pairs.join(",")]);
    }
    crate::privileged::run_streaming(&args, false, on_line).await
}

/// Names of the configuration templates, “default” first.
pub fn templates() -> Vec<String> {
    let mut names = std::collections::BTreeSet::new();
    for dir in ["/etc/snapper/config-templates", "/usr/share/snapper/config-templates"] {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if let Some(name) = entry.file_name().to_str().filter(|n| valid_template(n)) {
                names.insert(name.to_owned());
            }
        }
    }
    names.remove("default");
    std::iter::once("default".to_owned()).chain(names).collect()
}

/// Not the copies packages leave (`default.rpmnew`, `default~`).
fn valid_template(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn cleanup_info(value: &str) -> (&'static str, &'static str, &'static str) {
    CLEANUP_ALGORITHMS
        .iter()
        .find(|c| c.0 == value)
        .map(|c| (crate::i18n::tr(c.1), crate::i18n::tr(c.2), c.3))
        .unwrap_or((crate::i18n::tr("Other"), crate::i18n::tr("Other"), "dialog-question-symbolic"))
}

pub async fn connect() -> zbus::Result<SnapperProxy<'static>> {
    if crate::demo::is_on() {
        return crate::demo::connect().await;
    }
    let conn = zbus::Connection::system().await?;
    SnapperProxy::new(&conn).await
}

/// While it exists, no other program can delete snapshots of a configuration (nor, then, use their
/// numbers again).
pub struct Held(SnapperProxy<'static>, String);

/// What is done while it is held has to use the proxy it returns. `None` without permission: there is
/// only what is checked afterwards.
///
/// On its own connection: snapperd counts the lock once for each, so releasing it for something would
/// also do it for what is still going on. And it always releases it when the connection is closed.
pub async fn hold(config: &str) -> Result<(SnapperProxy<'static>, Option<Held>), String> {
    let proxy = same_process(&connect().await.map_err(|e| describe_error(&e))?).await.map_err(|e| describe_error(&e))?;
    match proxy.lock_config(config).await {
        Ok(()) => Ok((proxy.clone(), Some(Held(proxy, config.to_owned())))),
        Err(e) if is_permission_error(&e) => Ok((proxy, None)),
        Err(e) => Err(describe_error(&e)),
    }
}

/// Only for the snapperd that is running now: another that took its place would not know what this
/// one has locked, so its calls fail then.
async fn same_process(proxy: &SnapperProxy<'static>) -> zbus::Result<SnapperProxy<'static>> {
    let conn = proxy.inner().connection();
    let bus = zbus::fdo::DBusProxy::new(conn).await?;
    let name = zbus::names::WellKnownName::try_from("org.opensuse.Snapper")?;
    let owner = match bus.get_name_owner(name.clone().into()).await {
        Ok(owner) => owner,
        Err(_) => {
            bus.start_service_by_name(name.clone(), Default::default()).await?;
            bus.get_name_owner(name.into()).await?
        }
    };
    SnapperProxy::builder(conn).destination(owner)?.build().await
}

impl Drop for Held {
    fn drop(&mut self) {
        let (proxy, config) = (self.0.clone(), std::mem::take(&mut self.1));
        gtk::glib::spawn_future_local(async move { proxy.unlock_config(&config).await });
    }
}

/// The snapshots of a configuration, if it still is the one of `subvolume`.
pub async fn list(proxy: &SnapperProxy<'_>, config: &str, subvolume: &str) -> zbus::Result<Vec<Snapshot>> {
    let rows = proxy.list_snapshots(config).await?;
    check_config(proxy, config, subvolume).await.map_err(zbus::Error::Failure)?;
    let subvolume = subvolume.into();
    Ok(rows.into_iter().map(|row| row.of(&subvolume)).collect())
}

/// Whether something was not done because it is not what was shown anymore.
pub fn is_changed(e: &zbus::Error) -> bool {
    matches!(e, zbus::Error::Failure(why) if *why == explain("refused\0changed"))
}

/// The snapshot, only if it still is the one that was shown, and of that subvolume.
pub async fn still_there(proxy: &SnapperProxy<'_>, config: &str, shown: &Snapshot) -> zbus::Result<Snapshot> {
    check_config(proxy, config, &shown.subvolume).await.map_err(zbus::Error::Failure)?;
    fresh(proxy, config, shown).await
}

/// The same for several of the same subvolume.
pub async fn still_those(proxy: &SnapperProxy<'_>, config: &str, shown: &[&Snapshot]) -> zbus::Result<()> {
    let Some(first) = shown.first() else { return Ok(()) };
    if shown.iter().any(|s| s.subvolume != first.subvolume) {
        return Err(zbus::Error::Failure(explain("refused\0changed")));
    }
    // The whole list may be long: only instead of many calls
    if shown.len() <= 16 {
        check_config(proxy, config, &first.subvolume).await.map_err(zbus::Error::Failure)?;
        for snapshot in shown {
            fresh(proxy, config, snapshot).await?;
        }
        return Ok(());
    }
    let now: HashMap<u32, Snapshot> = list(proxy, config, &first.subvolume).await?.into_iter().map(|s| (s.number, s)).collect();
    let same = shown.iter().all(|s| now.get(&s.number).is_some_and(|now| now.is_same(s)));
    if same { Ok(()) } else { Err(zbus::Error::Failure(explain("refused\0changed"))) }
}

/// Whether it is read-only, if it still is the one that was shown.
pub async fn is_read_only(proxy: &SnapperProxy<'_>, config: &str, shown: &Snapshot) -> zbus::Result<bool> {
    let read_only = proxy.is_snapshot_read_only(config, shown.number).await;
    still_there(proxy, config, shown).await?;
    read_only
}

/// Reads it again, once the configuration is known to be the same.
pub async fn fresh(proxy: &SnapperProxy<'_>, config: &str, shown: &Snapshot) -> zbus::Result<Snapshot> {
    let fresh = proxy.get_snapshot(config, shown.number).await?.of(&shown.subvolume);
    if fresh.is_same(shown) { Ok(fresh) } else { Err(zbus::Error::Failure(explain("refused\0changed"))) }
}

/// Snapshots as they were shown, and the subvolume of their configuration. A page can be open for hours,
/// and meanwhile another program may delete one and its number be given to a new one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shown {
    pub subvolume: String,
    /// Its snapshots are separate filesystems, mounted only while they are read
    pub lvm: bool,
    pub snapshots: Vec<Snapshot>,
}

impl Shown {
    pub fn new(subvolume: &str, lvm: bool, snapshots: impl IntoIterator<Item = Snapshot>) -> Self {
        Shown { subvolume: subvolume.to_owned(), lvm, snapshots: snapshots.into_iter().collect() }
    }

    /// Only those of `numbers` (0, the current system, is not one). It fails if one was not shown.
    pub fn only(&self, numbers: &[u32]) -> zbus::Result<Shown> {
        let row = |n: &u32| self.snapshots.iter().find(|s| s.number == *n).cloned();
        let rows: Option<Vec<Snapshot>> = numbers.iter().filter(|n| **n != 0).map(row).collect();
        let changed = || zbus::Error::Failure(explain("refused\0changed"));
        Ok(Shown { subvolume: self.subvolume.clone(), lvm: self.lvm, snapshots: rows.ok_or_else(changed)? })
    }

    /// What the helper needs to check it again, once the user is authorized, and `kind`: how to give the paths.
    fn for_helper(&self, kind: &str) -> Vec<std::ffi::OsString> {
        let dates: Vec<String> = self.snapshots.iter().map(|s| format!("{}={}", s.number, s.date)).collect();
        vec![kind.into(), self.subvolume.clone().into(), dates.join(" ").into()]
    }

    /// Fails if any of them, or the configuration, is not the same anymore.
    pub async fn check(&self, proxy: &SnapperProxy<'_>, config: &str) -> zbus::Result<()> {
        check_config(proxy, config, &self.subvolume).await.map_err(zbus::Error::Failure)?;
        for snapshot in &self.snapshots {
            if *snapshot.subvolume != *self.subvolume {
                return Err(zbus::Error::Failure(explain("refused\0changed")));
            }
            fresh(proxy, config, snapshot).await?;
        }
        Ok(())
    }
}

/// Compares two snapshots (0 = current system) of those `shown`, and frees the comparison in snapperd.
/// Names are returned in canonical form (see `changes::canonical`).
pub async fn compare(
    proxy: &SnapperProxy<'_>,
    config: &str,
    shown: &Shown,
    [n1, n2]: [u32; 2],
    on_count: impl FnOnce(u32),
) -> zbus::Result<crate::changes::Tree> {
    let shown = shown.only(&[n1, n2])?;
    shown.check(proxy, config).await?;
    // snapperd finds a comparison by the connection and these three: with two at once, the second would
    // read the first. It forgets those of a connection that closes, however this ends
    let own = connect().await?;
    let files = compare_alone(&own, config, n1, n2, on_count).await;
    let _ = own.inner().connection().clone().close().await;
    files.map(|mut tree| {
        tree.shown = shown;
        tree
    })
}

async fn compare_alone(
    proxy: &SnapperProxy<'_>,
    config: &str,
    n1: u32,
    n2: u32,
    on_count: impl FnOnce(u32),
) -> zbus::Result<crate::changes::Tree> {
    let start = std::time::Instant::now();
    let expected = proxy.create_comparison(config, n1, n2).await?;
    on_count(expected);
    gtk::glib::g_debug!("snapper-gtk", "CreateComparison: {:?} ({expected} rutas)", start.elapsed());
    let start = std::time::Instant::now();
    let files = files_by_pipe(proxy, config, n1, n2).await;
    let files = match files {
        // old snapper without GetFilesByPipe
        Err(e) if is_unknown_method(&e) => {
            match proxy.get_files(config, n1, n2).await {
                Ok(list) => gtk::gio::spawn_blocking(move || {
                    let mut tree = crate::changes::Tree::new();
                    for f in list {
                        tree.insert(&crate::changes::canonical(&f.name), f.status);
                    }
                    tree
                }).await.map_err(|_| zbus::Error::Failure(crate::i18n::tr("Error processing changes").into())),
                Err(e) => Err(e),
            }
        }
        other => other,
    };
    gtk::glib::g_debug!("snapper-gtk", "Read and tree: {:?}", start.elapsed());
    let _ = proxy.delete_comparison(config, n1, n2).await;
    // CreateComparison says how many files there are; a shorter list is not reliable
    // (restoring “what is shown” would silently leave things out).
    let files = files?;
    if files.total != expected as usize {
        return Err(zbus::Error::Failure(crate::trf!("The change list was incomplete: {arg0} of {expected} files", arg0 = files.total, expected = expected)));
    }
    Ok(files)
}

pub fn is_unknown_method(e: &zbus::Error) -> bool {
    match e {
        zbus::Error::FDO(f) => matches!(**f, zbus::fdo::Error::UnknownMethod(_)),
        zbus::Error::MethodError(name, _, _) => name.as_str().ends_with("UnknownMethod"),
        _ => false,
    }
}

/// Reads the list from the pipe: one line per file, “name status [more fields]”.
async fn files_by_pipe(
    proxy: &SnapperProxy<'_>,
    config: &str,
    n1: u32,
    n2: u32,
) -> zbus::Result<crate::changes::Tree> {
    let fd: std::os::fd::OwnedFd = proxy.get_files_by_pipe(config, n1, n2).await?.into();
    gtk::gio::spawn_blocking(move || {
        parse_pipe(std::io::BufReader::with_capacity(65536, std::fs::File::from(fd)))
    })
    .await
    .map_err(|_| zbus::Error::Failure(crate::i18n::tr("Error reading the change list").into()))?
    .map_err(|e: std::io::Error| zbus::Error::Failure(e.to_string()))
}

/// A malformed line invalidates the whole list (it is not silently dropped).
fn parse_pipe(mut input: impl std::io::BufRead) -> std::io::Result<crate::changes::Tree> {
    let mut tree = crate::changes::Tree::new();
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        if input.read_until(b'\n', &mut buffer)? == 0 { break; }
        let line = buffer.strip_suffix(b"\n").unwrap_or(&buffer);
        if line.is_empty() { continue; }
        // Names as bytes: two that are not UTF-8 would look the same as text
        let mut fields = line.split(|b| *b == b' ');
        let name = fields.next().filter(|s| !s.is_empty());
        match (name, fields.next().and_then(|s| std::str::from_utf8(s).ok()?.parse().ok())) {
            (Some(name), Some(status)) => match std::str::from_utf8(name) {
                Ok(name) if !name.contains('\\') => tree.insert(name, status),
                _ => tree.insert(&crate::changes::escape(&crate::changes::unescape_bytes(name)), status),
            },
            _ => return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                crate::trf!("Invalid line in the change list: {line}", line = format!("{:?}", String::from_utf8_lossy(line))),
            )),
        }
    }
    Ok(tree)
}

pub fn is_permission_error(e: &zbus::Error) -> bool {
    matches!(e, zbus::Error::MethodError(name, _, _)
        if name.as_str().ends_with("no_permissions") || name.as_str().ends_with("AccessDenied"))
}

/// `GetConfig` over D-Bus; if snapperd denies it, reads it through the shared session.
pub async fn get_config(proxy: &SnapperProxy<'_>, config: &str) -> Result<Config, String> {
    match proxy.get_config(config).await {
        Ok(c) => Ok(c),
        Err(e) if is_permission_error(&e) => {
            let mut attrs = HashMap::new();
            crate::admin::request("settings", &[config], |line| {
                let line = String::from_utf8_lossy(line);
                if let Some((key, value)) = line.split_once('\0') {
                    attrs.insert(key.to_owned(), value.to_owned());
                }
            }).await?;
            // Over D-Bus the subvolume comes apart
            let subvolume = attrs.remove("SUBVOLUME").unwrap_or_default();
            Ok(Config { name: config.to_owned(), subvolume, attrs })
        }
        Err(e) => Err(describe_error(&e)),
    }
}

/// `SetConfig` over D-Bus; if snapperd denies it (only root may), through the shared session.
pub async fn set_config(config: &str, subvolume: &str, changes: &HashMap<String, String>) -> Result<(), String> {
    if changes.is_empty() {
        return Ok(());
    }
    change_config(config, subvolume, Some(changes)).await
}

pub async fn delete_config(config: &str, subvolume: &str) -> Result<(), String> {
    change_config(config, subvolume, None).await
}

/// Saves the `changes`, or deletes it without them. Only if it still is the one of `subvolume`:
/// another may have been created with its name.
async fn change_config(config: &str, subvolume: &str, changes: Option<&HashMap<String, String>>) -> Result<(), String> {
    let (proxy, held) = hold(config).await?;
    check_config(&proxy, config, subvolume).await?;
    let done = match changes {
        Some(changes) => proxy.set_config(config, borrowed(&to_wire(changes))).await,
        None => proxy.delete_config(config).await,
    };
    if held.is_some() {
        // Before the helper tries, or it would be locked out too. Doing it again later does no harm
        let _ = proxy.unlock_config(config).await;
    }
    match done {
        Ok(()) => Ok(()),
        Err(e) if is_permission_error(&e) => {
            // It checks the subvolume again, with a lock of its own
            let mut args = vec![config.to_owned(), subvolume.to_owned()];
            args.extend(changes.into_iter().flatten().map(|(k, v)| format!("{k}={v}")));
            let op = if changes.is_some() { "configure" } else { "unconfigure" };
            crate::admin::request(op, &args, |_| {}).await.map(|_| ()).map_err(|e| explain(&e))
        }
        Err(e) => Err(describe_error(&e)),
    }
}

/// `fstype` from [`lvm_fstype`]; without it snapper detects the filesystem.
pub async fn create_config(name: &str, subvolume: &str, template: &str, fstype: Option<&str>) -> Result<(), String> {
    let mut args = ["snapper", "-c", name, "create-config", "-t", template].map(String::from).to_vec();
    if let Some(fstype) = fstype {
        args.extend(["--fstype".into(), fstype.into()]);
    }
    args.push(subvolume.into());
    crate::privileged::run_as_admin(&args).await.map(|_| ())
}

/// What there is where snapper has to create `.snapshots`.
#[derive(Debug, PartialEq)]
pub enum SnapshotsDir {
    Missing,
    /// An empty subvolume, mounted from fstab: snapper can use it
    Adoptable,
    Occupied,
}

pub fn snapshots_dir(path: &str) -> SnapshotsDir {
    use std::os::unix::fs::MetadataExt;
    let dir = std::path::Path::new(path).join(".snapshots");
    // If it cannot be known, snapper will say
    let Ok(meta) = std::fs::symlink_metadata(&dir) else { return SnapshotsDir::Missing };
    let empty = match std::fs::read_dir(&dir) {
        Ok(mut entries) => entries.next().is_none(),
        // Only the administrator can see it: the helper checks it again anyway
        Err(e) => e.kind() == std::io::ErrorKind::PermissionDenied,
    };
    let mounted = std::fs::read("/proc/self/mountinfo").is_ok_and(|m| btrfs_mounts(&m).contains(&dir));
    let listed = std::fs::read("/etc/fstab").is_ok_and(|f| in_fstab(&f, &dir));
    if empty && mounted && listed && meta.ino() == SUBVOLUME_INODE {
        SnapshotsDir::Adoptable
    } else {
        SnapshotsDir::Occupied
    }
}

/// The root of every Btrfs subvolume
const SUBVOLUME_INODE: u64 = 256;

fn in_fstab(fstab: &[u8], dir: &std::path::Path) -> bool {
    fstab.split(|b| *b == b'\n').any(|line| {
        let mut fields = line.split(|b| b.is_ascii_whitespace()).filter(|f| !f.is_empty());
        fields.next().is_some_and(|f| !f.starts_with(b"#")) && fields.next().is_some_and(|f| mount_field(f) == dir)
            && fields.next().is_some_and(|kind| kind == b"btrfs" || kind == b"auto")
            && fields.next().is_none_or(|given| given.split(|b| *b == b',').all(|o| o != b"noauto"))
    })
}

/// Mounts a snapshot (on Btrfs nothing is needed) and returns its folder. On LVM it also checks that
/// it can be seen from here, as some versions of snapperd mount it only for themselves (bsc#1216191),
/// and that it is the right one. Otherwise everything would look deleted.
/// It has to be the one that was `shown` with that number.
pub async fn mount(
    proxy: &SnapperProxy<'static>, config: &str, shown: &Shown, number: u32, by_user: bool,
) -> zbus::Result<String> {
    let shown = shown.only(&[number])?;
    let lvm = shown.lvm;
    // What the user asks for stays: Snapper would even delete one that is mounted
    let held = if by_user && lvm { Some(hold(config).await.map_err(zbus::Error::Failure)?) } else { None };
    let proxy = held.as_ref().map_or(proxy, |(held, _)| held);
    shown.check(proxy, config).await?;
    // On LVM only for a moment until it is checked: a request of the user is only one for everyone,
    // so undoing it could take away that of someone else
    let folder = path_from_wire(&proxy.mount_snapshot(config, number, by_user && !lvm).await?);
    if lvm {
        let mounts = std::fs::read("/proc/self/mountinfo").unwrap_or_default();
        if let Err(wrong) = check_mounted(&mounts, folder.as_ref(), number, logical_volume) {
            let _ = proxy.umount_snapshot(config, number, false).await;
            return Err(zbus::Error::Failure(match wrong {
                Wrong::Unseen => explain("refused\0unseen"),
                Wrong::Unknown => explain(&format!("refused\0unmounted\0{number}")),
            }));
        }
        // Before it was mounted it could be another one, if it is only for reading
        if let Err(e) = shown.check(proxy, config).await {
            let _ = proxy.umount_snapshot(config, number, false).await;
            return Err(e);
        }
        if by_user {
            let asked = proxy.mount_snapshot(config, number, true).await;
            let _ = proxy.umount_snapshot(config, number, false).await;
            asked?;
        }
    }
    Ok(folder)
}

/// Where snapperd has (or would have) a snapshot.
pub async fn mount_point(proxy: &SnapperProxy<'_>, config: &str, number: u32) -> zbus::Result<String> {
    proxy.get_mount_point(config, number).await.map(|p| path_from_wire(&p))
}

/// The name of a logical volume, from the major:minor of what is mounted.
fn logical_volume(device: &str) -> Option<String> {
    Some(std::fs::read_to_string(format!("/sys/dev/block/{device}/dm/name")).ok()?.trim_end().to_owned())
}

#[derive(Debug, PartialEq)]
enum Wrong {
    /// Nothing is mounted there
    Unseen,
    /// It is not known to be the volume of the snapshot
    Unknown,
}

/// `folder` is that of a snapshot. The subvolume may be reached through a link, which the list of
/// mounts does not have; what is inside may not be readable by the user.
fn check_mounted(
    mountinfo: &[u8], folder: &std::path::Path, number: u32, volume: impl Fn(&str) -> Option<String>,
) -> Result<(), Wrong> {
    let mounts: Vec<(&str, &[u8], std::path::PathBuf)> = mountinfo.split(|b| *b == b'\n').filter_map(|line| {
        let mut fields = line.split(|b| *b == b' ').skip(2);
        Some((std::str::from_utf8(fields.next()?).ok()?, fields.next()?, mount_field(fields.next()?)))
    }).collect();
    let top = folder.ancestors().nth(3).ok_or(Wrong::Unknown)?;
    let real = top.canonicalize().unwrap_or_else(|_| top.to_owned());
    let folder = real.join(folder.strip_prefix(top).map_err(|_| Wrong::Unknown)?);
    let (device, root, _) = mounts.iter().rev().find(|(_, _, target)| *target == folder).ok_or(Wrong::Unseen)?;
    // All of it, not one of its folders
    if *root != b"/" {
        return Err(Wrong::Unknown);
    }
    let (origin, ..) = mounts.iter().filter(|(_, _, target)| real.starts_with(target))
        .max_by_key(|(_, _, target)| target.as_os_str().len()).ok_or(Wrong::Unknown)?;
    let name = volume(origin).map(|origin| format!("{origin}--snapshot{number}"));
    if name.is_some() && name == volume(device) { Ok(()) } else { Err(Wrong::Unknown) }
}

/// The Btrfs filesystem of a device: one with several disks can be mounted by any of them.
pub fn btrfs_of(source: &std::path::Path) -> Option<std::ffi::OsString> {
    let real = source.canonicalize().ok()?;
    std::fs::read_dir("/sys/fs/btrfs").ok()?.flatten()
        .find(|uuid| uuid.path().join("devices").join(real.file_name().unwrap_or_default()).exists())
        .map(|uuid| uuid.file_name())
}

/// Whether two folders are on the same disk, or it is not known.
pub fn may_share_disk(
    mountinfo: &[u8], a: &std::path::Path, b: &std::path::Path, disk: impl Fn(&std::path::Path) -> Option<std::ffi::OsString>,
) -> bool {
    let source = |path: &std::path::Path| {
        let path = &path.canonicalize().unwrap_or_else(|_| path.to_owned());
        mountinfo.split(|b| *b == b'\n').filter_map(|line| {
            let fields: Vec<&[u8]> = line.split(|b| *b == b' ').collect();
            let dash = fields.iter().position(|f| *f == b"-")?;
            Some((mount_field(fields.get(4)?), *fields.get(dash + 2)?))
        }).filter(|(target, _)| path.starts_with(target)).max_by_key(|(target, _)| target.as_os_str().len())
    };
    match (source(a), source(b)) {
        (Some((_, a)), Some((_, b))) if a != b => match (disk(&mount_field(a)), disk(&mount_field(b))) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        },
        _ => true,
    }
}

fn btrfs_mounts(mountinfo: &[u8]) -> Vec<std::path::PathBuf> {
    let mut mounts = Vec::new();
    for line in mountinfo.split(|b| *b == b'\n') {
        let fields: Vec<&[u8]> = line.split(|b| *b == b' ').collect();
        let fstype = fields.iter().position(|f| *f == b"-").and_then(|dash| fields.get(dash + 1));
        if let (Some(dir), Some(b"btrfs")) = (fields.get(4), fstype.copied()) {
            mounts.push(mount_field(dir));
        }
    }
    mounts
}

/// Mounted Btrfs subvolumes that snapper could take care of and does not yet.
pub fn unconfigured_subvolumes(configs: &[Config]) -> Vec<String> {
    use std::os::unix::fs::MetadataExt;
    let mountinfo = std::fs::read("/proc/self/mountinfo").unwrap_or_default();
    let swaps = std::fs::read("/proc/swaps").unwrap_or_default();
    let configured: Vec<&str> = configs.iter().map(|c| c.subvolume.as_str()).collect();
    let mut found = suggested_subvolumes(&mountinfo, &swaps, &configured);
    found.retain(|dir| std::fs::metadata(dir).is_ok_and(|m| m.ino() == SUBVOLUME_INODE));
    found
}

fn suggested_subvolumes(mountinfo: &[u8], swaps: &[u8], configured: &[&str]) -> Vec<String> {
    let mounts = btrfs_mounts(mountinfo);
    // Btrfs takes no snapshots of a subvolume with swap in use
    let swap: Vec<_> = swaps.split(|b| *b == b'\n').skip(1)
        .filter_map(|line| line.split(|b| b.is_ascii_whitespace()).next()).map(mount_field)
        .filter_map(|file| mounts.iter().filter(|m| file.starts_with(m)).max_by_key(|m| m.as_os_str().len()))
        .collect();
    let mut found: Vec<String> = mounts.iter()
        .filter(|dir| !swap.contains(dir) && !dir.starts_with("/run") && !dir.iter().any(|c| c == ".snapshots"))
        .filter_map(|dir| dir.to_str())
        .filter(|dir| !configured.contains(dir))
        .map(str::to_owned)
        .collect();
    found.sort();
    found.dedup();
    found
}

/// Like [`create_config`], keeping the empty subvolume mounted on `.snapshots`.
pub async fn create_config_adopting(name: &str, subvolume: &str, template: &str) -> Result<(), String> {
    crate::admin::request("adopt", &[name, template, subvolume], |_| {}).await.map(|_| ())
}

/// One field of /proc/self/mountinfo, with its octal escapes (`\040`) decoded.
pub fn mount_field(field: &[u8]) -> std::path::PathBuf {
    use std::os::unix::ffi::OsStringExt;
    let mut out = Vec::with_capacity(field.len());
    let mut i = 0;
    while i < field.len() {
        if field[i] == b'\\' && i + 3 < field.len() && field[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
            let v = field[i + 1..i + 4].iter().fold(0u32, |acc, c| acc * 8 + u32::from(c - b'0'));
            if let Ok(byte) = u8::try_from(v) {
                out.push(byte);
                i += 4;
                continue;
            }
        }
        out.push(field[i]);
        i += 1;
    }
    std::path::PathBuf::from(std::ffi::OsString::from_vec(out))
}

/// `--fstype` for a new configuration on `path`. Snapper detects the type from
/// the mount that contains the path, but it reports ext4 or xfs as such, and
/// snapper only takes snapshots of them on thin-provisioned LVM (“lvm(ext4)”).
/// None for anything else (Btrfs, unknown): snapper detects or rejects it.
pub fn lvm_fstype(mountinfo: &[u8], path: &str) -> Option<String> {
    let path = std::path::Path::new(path);
    let mut best: Option<(std::path::PathBuf, String)> = None;
    for line in mountinfo.split(|b| *b == b'\n') {
        let fields: Vec<&[u8]> = line.split(|b| *b == b' ').collect();
        let (Some(dir), Some(dash)) = (fields.get(4), fields.iter().position(|f| *f == b"-")) else { continue };
        let Some(fstype) = fields.get(dash + 1) else { continue };
        let dir = mount_field(dir);
        if path.starts_with(&dir) && best.as_ref().is_none_or(|(b, _)| dir.as_os_str().len() >= b.as_os_str().len()) {
            best = Some((dir, String::from_utf8_lossy(fstype).into_owned()));
        }
    }
    match best?.1.as_str() {
        "ext4" | "ext4dev" => Some("lvm(ext4)".into()),
        "xfs" => Some("lvm(xfs)".into()),
        _ => None,
    }
}

/// Returns `paths` to the state they had in `n1`.
/// Progress of `snapper -v undochange`.
#[derive(Default, Clone, Debug)]
pub struct UndoProgress {
    /// Total announced by snapper (“create:N modify:N delete:N”); 0 until known.
    /// If the restore is split into several calls, adds up what all of them announced.
    pub total: u32,
    /// Total announced by the calls already finished.
    prior_total: u32,
    /// Total announced so far (finished + the current one).
    announced: u32,
    /// Minimum known in advance: with several calls, the number of paths
    /// requested, so the percentage does not go back when another batch starts.
    expected: u32,
    pub done: u32,
    /// This call has already announced its total.
    started: bool,
    /// Last processed path (“creating /…”, “modifying /…”, “deleting /…”).
    pub current: String,
}

impl UndoProgress {
    /// Parses a line of snapper's output. Returns whether anything changed.
    pub fn feed(&mut self, line: &str) -> bool {
        // Only once: a name with a line break may look like another
        if line.starts_with("create:") && !std::mem::replace(&mut self.started, true) {
            // create:%d modify:%d delete:%d
            let batch: u32 = line
                .split(' ')
                .filter_map(|field| field.split_once(':')?.1.parse::<u32>().ok())
                .sum();
            self.announced = self.prior_total + batch;
            self.total = self.announced.max(self.expected);
            return true;
        }
        for prefix in ["creating ", "modifying ", "deleting "] {
            if let Some(path) = line.strip_prefix(prefix) {
                // A name with a line break may look like another path
                let most = if self.announced > 0 { self.announced } else { u32::MAX };
                self.done = (self.done + 1).min(most);
                self.current = path.to_string();
                return true;
            }
        }
        false
    }

    /// Closes a call: what the next one announces is added to what is already done.
    fn next_call(&mut self) {
        self.started = false;
        self.prior_total = self.announced.max(self.done);
        self.announced = self.prior_total;
        self.total = self.prior_total.max(self.expected);
    }
}

/// Error of a restore. `touched`: files may have been changed
/// before the error (e.g. one batch finished and the next one failed).
#[derive(Debug)]
pub struct UndoError {
    pub message: String,
    pub touched: bool,
    /// Snapper warnings from the batches that did finish.
    pub warnings: String,
}

/// A path to restore. `removes`: the restore deletes it (it did not exist in
/// the target snapshot); it matters for the order if it is split into several calls.
pub struct UndoItem {
    pub path: String,
    pub removes: bool,
}

/// Returns `paths` (canonical form) to the state they had in `n1`, reporting
/// progress with snapper's verbose output (`-v`). Returns the warnings
/// snapper wrote to the error output (e.g. “failed to modify …”).
/// Byte limit for paths per invocation when passed as arguments
/// (with plenty of margin below the system maximum, usually 2 MB in total).
const ARGS_LIMIT: usize = 64 * 1024;

/// One `snapper undochange` call: paths in a file (`-i`) and/or as arguments.
#[derive(Debug, PartialEq)]
struct UndoCall {
    file: Vec<Vec<u8>>,
    args: Vec<Vec<u8>>,
}

/// What is known of a finished restore.
#[derive(Default)]
pub struct Undone {
    /// What snapper wrote to the error output
    pub warnings: String,
    /// Those it could not restore. It announces each one before trying, and ends well all the same.
    pub failed: u32,
}

impl Undone {
    fn add(&mut self, errors: &str) {
        let failures = ["failed to create ", "failed to modify ", "failed to delete "];
        self.failed += errors.lines().filter(|l| failures.iter().any(|f| l.starts_with(f))).count() as u32;
        if !self.warnings.is_empty() && !errors.is_empty() {
            self.warnings.push('\n');
        }
        self.warnings.push_str(errors);
    }
}

/// Splits the paths into calls so as not to exceed the argument limit.
///
/// With few paths everything goes in one call and snapper orders it itself. If they
/// have to be split, the application sets the order between calls:
/// - first what is deleted, with the contents before their folder (reverse
///   order), so as not to try to delete a folder that still has contents;
/// - then what is created or modified, with each folder before its
///   contents (forward order), so that it exists before its contents are created.
///
/// Within that order, consecutive runs of normal paths go in a
/// file (`-i`, one per line). A path with a line break does not fit in it
/// and goes as an argument, in batches below the limit. snapper does not accept
/// a file and arguments at the same time, so they are separate calls.
fn plan_undo(items: Vec<(Vec<u8>, bool)>) -> Vec<UndoCall> {
    let total: usize = items.iter().map(|(p, _)| p.len() + 1).sum();
    if total <= ARGS_LIMIT {
        return vec![UndoCall { file: Vec::new(), args: items.into_iter().map(|(p, _)| p).collect() }];
    }
    let (mut removes, mut rest): (Vec<_>, Vec<_>) = items.into_iter().partition(|(_, r)| *r);
    removes.sort_by(|a, b| b.0.cmp(&a.0));
    rest.sort_by(|a, b| a.0.cmp(&b.0));
    let mut calls: Vec<UndoCall> = Vec::new();
    // Argument bytes of the last call
    let mut args_size = 0;
    for (p, _) in removes.into_iter().chain(rest) {
        let in_file = !p.contains(&b'\n');
        let fits = match calls.last() {
            Some(c) if in_file => !c.file.is_empty(),
            Some(c) => c.file.is_empty() && args_size + p.len() < ARGS_LIMIT,
            None => false,
        };
        if !fits {
            calls.push(UndoCall { file: Vec::new(), args: Vec::new() });
            args_size = 0;
        }
        if !in_file {
            args_size += p.len() + 1;
        }
        let c = calls.last_mut().unwrap();
        if in_file { c.file.push(p) } else { c.args.push(p) }
    }
    calls
}

// The privileged helper builds its own private file for large restore lists.
fn undo_argv(config: &str, n1: u32, n2: u32, call: UndoCall) -> (&'static str, Vec<std::ffi::OsString>) {
    let mut argv: Vec<std::ffi::OsString> =
        vec!["snapper".into(), "-v".into(), "-c".into(), config.into(), "undochange".into(), format!("{n1}..{n2}").into()];
    let (kind, paths) = if call.file.is_empty() { ("run", call.args) } else { ("list", call.file) };
    argv.extend(paths.into_iter().map(std::ffi::OsString::from_vec));
    (kind, argv)
}

/// Path for `snapper undochange`, which looks files up by their absolute path
/// on the system; comparisons list them relative to the subvolume.
fn system_path(subvolume: &str, path: &[u8]) -> Vec<u8> {
    let mut out = subvolume.trim_end_matches('/').as_bytes().to_vec();
    out.extend_from_slice(path);
    out
}

pub async fn undo_change(
    config: &str,
    shown: &Shown,
    n1: u32,
    n2: u32,
    items: &[UndoItem],
    mut on_progress: impl FnMut(&UndoProgress),
) -> Result<Undone, UndoError> {
    let raw: Vec<(Vec<u8>, bool)> =
        items.iter().map(|i| (system_path(&shown.subvolume, &crate::changes::unescape(&i.path)), i.removes)).collect();
    let calls = plan_undo(raw);
    let mut progress = UndoProgress::default();
    if calls.len() > 1 {
        progress.expected = items.len() as u32;
        progress.total = progress.expected;
    }
    let mut out = Undone::default();
    // If something fails after a finished batch (or after processing some file),
    // the system has already partly changed
    let fail = |message: String, finished: usize, done: u32, warnings: &str| {
        let nothing_ran = finished == 0
            && done == 0
            && (message == crate::privileged::AUTH_CANCELLED || message == crate::privileged::NOT_AUTHORIZED
                || message.starts_with(REFUSED));
        UndoError { message: explain(&message), touched: !nothing_ran, warnings: warnings.to_string() }
    };
    for (finished_calls, call) in calls.into_iter().enumerate() {
        let (kind, argv) = undo_argv(config, n1, n2, call);
        let argv = [shown.for_helper(kind), argv].concat();
        let res = crate::admin::request("shown", &argv, |line| {
            if progress.feed(&String::from_utf8_lossy(line)) {
                on_progress(&progress);
            }
        }).await;
        match res {
            Ok(warnings) => out.add(&warnings),
            Err(e) => return Err(fail(e, finished_calls, progress.done, &out.warnings)),
        }
        progress.next_call();
    }
    Ok(out)
}

/// `snapper rollback N` (only “root” on btrfs): creates a read-write
/// snapshot of N and sets it as the boot subvolume. A reboot is needed.
/// `token`: the plan the user agreed to. `options`: what to put on the snapshots it creates.
pub async fn rollback(
    config: &str, number: u32, token: &str, options: &[String], mut on_line: impl FnMut(&str),
) -> Result<(), String> {
    let mut args = vec![config.to_owned(), number.to_string(), token.to_owned()];
    args.extend_from_slice(options);
    crate::admin::request("rollback", &args, |line| on_line(&String::from_utf8_lossy(line))).await
        .map(|_| ()).map_err(|e| explain(&e))
}

/// How a subvolume can go back to a snapshot as a whole.
#[derive(Debug, PartialEq)]
pub enum RollbackPlan {
    /// The system starts from Btrfs's default subvolume: `snapper rollback`. With what to warn of,
    /// and what identifies the plan: if it is another one when it is done, it has to be asked again.
    Snapper { token: String, notes: Vec<String> },
    /// It is found by its name: a copy of the snapshot takes its place.
    Swap { path: String, token: String, notes: Vec<String> },
    /// Not without changing the system settings, and why.
    Refused(String),
}

/// Looks at how the system mounts the subvolume, without changing anything.
pub async fn rollback_plan(config: &str, number: u32) -> Result<RollbackPlan, String> {
    let mut lines = Vec::new();
    crate::admin::request("plan", &[config, &number.to_string()], |line| {
        lines.push(line.split(|b| *b == 0).map(|f| String::from_utf8_lossy(f).into_owned()).collect::<Vec<_>>());
    })
    .await?;
    Ok(parse_plan(&lines))
}

fn parse_plan(lines: &[Vec<String>]) -> RollbackPlan {
    use crate::i18n::tr;
    let fields: Vec<Vec<&str>> = lines.iter().map(|l| l.iter().map(String::as_str).collect()).collect();
    let notes = || {
        fields[1..].iter().filter_map(|note| match note.as_slice() {
                ["boot"] => Some(tr("/boot is not part of this snapshot and will not be rolled back.").to_string()),
                ["kernel", version] => Some(crate::trf!("When restarting, choose the kernel {version} in the boot menu: this snapshot does not have the modules of the newest one.", version = version)),
                ["unknown"] => Some(tr("It could not be checked whether this snapshot has the modules of the kernel in /boot. Without them the system would not start properly.").to_string()),
                _ => None,
        }).collect()
    };
    match fields.first().map(Vec::as_slice) {
        Some(["snapper", _, token]) => RollbackPlan::Snapper { token: token.to_string(), notes: notes() },
        Some(["swap", path, token]) => RollbackPlan::Swap { path: path.to_string(), token: token.to_string(), notes: notes() },
        Some(["refused", why, about @ ..]) => RollbackPlan::Refused(reason(why, about)),
        _ => RollbackPlan::Refused(reason("", &[])),
    }
}

/// How the helper starts an error that is a reason of its own, with its fields.
const REFUSED: &str = "refused\0";

/// An error of the helper, for the user.
pub fn explain(error: &str) -> String {
    match error.strip_prefix(REFUSED) {
        Some(rest) => {
            let fields: Vec<&str> = rest.split('\0').collect();
            reason(fields[0], &fields[1..])
        }
        None => crate::privileged::display_error(error).to_owned(),
    }
}

fn reason(why: &str, about: &[&str]) -> String {
    use crate::i18n::tr;
    let list = about.join(", ");
    match (why, about) {
        ("changed", _) => tr("Something has changed since you were asked, so nothing has been done. Try again.").into(),
        ("halfway", [n, path, detail @ ..]) => format!("{}\n\n{}", crate::trf!("The rollback failed and could not be fully undone. Nothing has been deleted: the previous contents may be in snapshot #{n} or in the subvolume “{path}”. Do not delete either of them before checking.", n = n, path = path), detail.join("\n")),
        ("unseen", _) => tr("This version of Snapper has a bug with LVM: other programs cannot read its snapshots. The user guide explains how to fix it.").into(),
        ("unmounted", [n, ..]) => crate::trf!("Could not check that what is mounted is snapshot #{n}, so it is not used.", n = n),
        ("fixed", _) => tr("The system does not mount it by the name of its subvolume (subvol=…), so after restarting it would use the current version again. Checkpoints does not change the system settings.").into(),
        ("missing", [package, ..]) => crate::trf!("This needs the package “{package}”, which is not installed.", package = package),
        ("pending", _) => tr("A previous rollback is waiting for a restart. Restart first.").into(),
        ("mounted", _) => crate::trf!("Something is mounted inside it: {list}", list = list),
        ("nested", _) => crate::trf!("These subvolumes inside it have no place in this snapshot: {list}", list = list),
        ("kernel", _) => tr("This snapshot does not have the modules of any kernel in /boot, so the system would not start properly.").into(),
        _ => tr("This system is not set up to roll back to a snapshot.").into(),
    }
}

/// Puts a writable copy of the snapshot in the place of the subvolume. Returns the number of the
/// snapshot with what was there, and whether the change can already be seen (or after restarting).
pub async fn swap(config: &str, number: u32, token: &str, options: &[String]) -> Result<(u32, bool, String), String> {
    let mut args = vec![config.to_owned(), number.to_string(), token.to_owned()];
    args.extend_from_slice(options);
    let mut out = None;
    crate::admin::request("swap", &args, |line| {
        let line = String::from_utf8_lossy(line);
        let mut fields = line.splitn(3, '\0');
        out = fields.next().and_then(|n| n.parse().ok()).zip(fields.next())
            .map(|(n, when)| (n, when == "now", fields.next().unwrap_or_default().to_owned()));
    })
    .await
    .map_err(|e| explain(&e))?;
    out.ok_or_else(|| crate::i18n::tr("no output").into())
}

pub fn describe_error(e: &zbus::Error) -> String {
    match e {
        zbus::Error::MethodError(name, msg, _) => {
            let n = name.as_str();
            if n.ends_with("no_permissions") || n.ends_with("AccessDenied") {
                crate::i18n::tr("Permission denied. Ask an administrator to check ALLOW_USERS and ALLOW_GROUPS for this Snapper configuration.")
                    .into()
            } else if n.ends_with("ServiceUnknown") {
                crate::i18n::tr("snapperd is not available. Is snapper installed?").into()
            } else {
                match msg {
                    Some(m) if !m.is_empty() => format!("{n}: {m}"),
                    _ => n.to_string(),
                }
            }
        }
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn subvolumes_without_configuration() {
        let line = |dir: &str, kind: &str| format!("31 1 0:27 /@ {dir} rw,noatime shared:1 - {kind} /dev/x rw\n");
        let info: String = [("/", "btrfs"), ("/home", "btrfs"), ("/srv/my\\040data", "btrfs"), ("/.snapshots", "btrfs"),
            ("/swap", "btrfs"), ("/boot", "ext4"), ("/run/media/x", "btrfs"), ("/", "btrfs")]
            .map(|(d, k)| line(d, k)).concat();
        let swaps = b"Filename Type Size Used Priority\n/swap/swapfile file 1 0 -2\n";
        assert_eq!(suggested_subvolumes(info.as_bytes(), swaps, &["/home"]), ["/", "/srv/my data"]);
        assert!(suggested_subvolumes(b"", b"", &[]).is_empty());
    }

    #[test]
    fn only_the_snapshot_itself_counts_as_mounted() {
        let top = std::env::temp_dir().join(format!("checkpoints-mounted-{}", std::process::id()));
        std::fs::create_dir_all(top.join("my data")).unwrap();
        let top = top.canonicalize().unwrap();
        std::os::unix::fs::symlink("my data", top.join("link")).unwrap();
        let root = std::cell::Cell::new("/");
        let line = |device: &str, dir: &str| format!("31 1 {device} {} {}/{dir} ro - ext4 /dev/x ro\n", root.get(), top.display());
        let volume = |device: &str| Some(match device {
            "253:4" => "vg-lv", "253:5" => "vg-lv--snapshot1", "253:6" => "vg-lv--snapshot12", _ => return None,
        }.to_owned());
        let seen = |device: &str, dir: &str, number| {
            let info = line("253:4", "my\\040data") + &line(device, "my\\040data/.snapshots/1/snapshot");
            check_mounted(info.as_bytes(), &top.join(dir), number, volume)
        };
        let ok = ["my data/.snapshots/1/snapshot", "link/.snapshots/1/snapshot"].map(|dir| seen("253:5", dir, 1));
        // Nothing there
        let unseen = ["my data/.snapshots/2/snapshot", "link/.snapshots/12/snapshot"].map(|dir| seen("253:5", dir, 2));
        // Another volume, that of another snapshot, or no volume at all (a tmpfs)
        let wrong = ["253:4", "253:6", "0:30"].map(|device| seen(device, "my data/.snapshots/1/snapshot", 1));
        // Only one of its folders
        root.set("/docs");
        let part = seen("253:5", "my data/.snapshots/1/snapshot", 1);
        std::fs::remove_dir_all(&top).unwrap();
        assert_eq!(part, Err(Wrong::Unknown));
        assert_eq!(ok, [Ok(()), Ok(())]);
        assert_eq!(unseen, [Err(Wrong::Unseen), Err(Wrong::Unseen)]);
        assert_eq!(wrong, [Err(Wrong::Unknown), Err(Wrong::Unknown), Err(Wrong::Unknown)]);
    }

    #[test]
    fn disks_of_the_configurations() {
        let mounts = b"1 0 0:20 /@ / rw - btrfs /dev/a rw\n2 1 0:21 /@home /home rw - btrfs /dev/a rw\n3 1 0:22 / /srv\\040x rw - btrfs /dev/b rw\n4 1 0:23 / /mnt rw - btrfs /dev/a2 rw\n5 1 0:24 / /new rw - btrfs /dev/new rw\n";
        // The first has two disks
        let disk = |source: &std::path::Path| match source.to_str()? {
            "/dev/a" | "/dev/a2" => Some("1".into()),
            "/dev/b" => Some("2".into()),
            _ => None,
        };
        let same = |a: &str, b: &str| may_share_disk(mounts, a.as_ref(), b.as_ref(), disk);
        assert!(same("/mnt", "/home") && !same("/mnt", "/srv x") && same("/new", "/home"));
        assert!(same("/", "/home") && same("/srv x/y", "/srv x") && !same("/home", "/srv x"));
        assert!(may_share_disk(b"", "/".as_ref(), "/home".as_ref(), disk));
    }

    /// As snapperd sends them: a mount point with accents and user data with a backslash.
    #[test]
    fn text_from_snapperd_and_back() {
        use zbus::zvariant::{serialized::Context, to_bytes, LE};
        let map = |k: &str, v: &str| HashMap::from([(k.to_owned(), v.to_owned())]);
        let context = Context::new_dbus(LE, 0);
        let data = to_bytes(context, &("home", r"/vol/caf\xc3\xa9", map("a", r"C:\\x"))).unwrap();
        let config: Config = data.deserialize().unwrap().0;
        assert_eq!(config.subvolume, "/vol/café");
        assert_eq!(config.attrs, map("a", r"C:\x"));
        assert_eq!(to_wire(&config.attrs), map("a", r"C:\\x"));
        assert_eq!(from_wire(r"/vol/\xff".into()), r"/vol/\xff");
        assert_ne!(path_from_wire(r"/vol/\xff"), path_from_wire(r"/vol/\\xff"));
        assert_eq!(path_from_wire(r"/vol/\xff"), r"/dev/null/vol/\xff");
        assert_eq!(path_from_wire("/vol/�"), "/vol/�");
        assert!(config.is_btrfs() && !config.is_lvm());
        assert_eq!(crate::changes::join(&config.subvolume, r"/a\\b"), std::path::Path::new(r"/vol/café/a\b"));
    }

    #[test]
    fn mounted_from_fstab() {
        let fstab = b"# UUID=1 /srv btrfs\nUUID=1  /.snapshots btrfs subvol=@.snapshots 0 0\n\nUUID=1\t/my\\040dir btrfs\n";
        assert!(in_fstab(fstab, "/.snapshots".as_ref()) && in_fstab(fstab, "/my dir".as_ref()));
        assert!(!in_fstab(fstab, "/srv".as_ref()));
        assert!(!in_fstab(b"UUID=1 /a ext4 defaults 0 0\nUUID=1 /a btrfs noauto,subvol=a 0 0", "/a".as_ref()));
    }

    #[test]
    fn cleanup_arguments() {
        let args = |c: Cleanup| c.args("home").join(" ");
        assert_eq!(args(Cleanup { algorithm: "number".into(), ..Default::default() }), "snapper -c home cleanup number");
        assert_eq!(
            args(Cleanup { algorithm: "all".into(), free_space: Some(20), path: Some("/home".into()) }),
            "snapper -c home cleanup --path /home --free-space 20GiB all"
        );
    }

    #[test]
    fn plans_say_what_to_warn_of() {
        let plan = |lines: &[&[&str]]| parse_plan(&lines.iter().map(|l| l.iter().map(|f| f.to_string()).collect()).collect::<Vec<_>>());
        assert_eq!(plan(&[&["snapper", "/", "id"], &["unknown"]]), RollbackPlan::Snapper {
            token: "id".into(),
            notes: vec!["It could not be checked whether this snapshot has the modules of the kernel in /boot. Without them the system would not start properly.".into()],
        });
        let RollbackPlan::Swap { path, token: _, notes } = plan(&[&["swap", "/", "id"], &["boot"], &["kernel", "6.1"], &["other"]]) else { panic!() };
        assert_eq!((path.as_str(), notes.len(), notes[1].contains("6.1")), ("/", 2, true));
        assert!(matches!(plan(&[&["refused", "mounted", "/a", "/b"]]), RollbackPlan::Refused(why) if why.contains("/a, /b")));
        for unknown in [&[][..], &[&["refused", "new reason"][..]], &[&["swap"][..]]] {
            assert!(matches!(plan(unknown), RollbackPlan::Refused(_)));
        }
        let halfway = explain("refused\0halfway\x007\0@.checkpoints-1\0first\nsecond");
        assert!(halfway.contains("#7") && halfway.contains("“@.checkpoints-1”") && halfway.ends_with("first\nsecond"));
        assert_eq!(explain("something else"), "something else");
    }

    #[test]
    fn kernel_with_a_fixed_subvolume() {
        assert!(has_fixed_subvolume("root=UUID=1 ro rootflags=subvol=@ quiet\n"));
        assert!(has_fixed_subvolume("rootflags=compress=zstd,subvolid=256"));
        assert!(!has_fixed_subvolume("root=UUID=1 rootflags=compress=zstd subvol=@"));
    }

    #[test]
    fn template_names() {
        assert!(valid_template("default") && valid_template("my-server_2"));
        assert!(!valid_template("default.rpmnew") && !valid_template("default~") && !valid_template(".x"));
    }

    #[test]
    fn lvm_fstype_uses_the_mount_that_contains_the_path() {
        let info = b"22 1 0:30 / / rw - btrfs /dev/sda2 rw\n\
40 22 253:7 / /srv/my\\040data rw,relatime shared:9 - xfs /dev/mapper/vg-data rw\n\
41 22 253:8 / /mnt/ext rw - ext4 /dev/mapper/vg-ext rw\n";
        assert_eq!(super::lvm_fstype(info, "/srv/my data"), Some("lvm(xfs)".into()));
        assert_eq!(super::lvm_fstype(info, "/srv/my data/sub/"), Some("lvm(xfs)".into()));
        assert_eq!(super::lvm_fstype(info, "/mnt/ext"), Some("lvm(ext4)".into()));
        assert_eq!(super::lvm_fstype(info, "/mnt/extra"), None);
        assert_eq!(super::lvm_fstype(info, "/home"), None);
    }

    use super::*;

    #[test]
    fn only_what_was_shown() {
        let row = |number| Snapshot {
            subvolume: "/srv".into(), number, kind: 0, pre_number: 0, date: 5, user: 0, description: String::new(), cleanup: String::new(), userdata: HashMap::new(),
        };
        let shown = Shown::new("/srv", false, [row(6), row(7)]);
        assert_eq!(shown.only(&[7, 0]).unwrap(), Shown::new("/srv", false, [row(7)]));
        assert_eq!(shown.only(&[0, 0]).unwrap().snapshots, []);
        assert!(shown.only(&[7, 8]).is_err());
        assert_eq!(shown.for_helper("list"), ["list", "/srv", "6=5 7=5"]);
        assert!(!row(7).is_same(&Snapshot { subvolume: "/other".into(), ..row(7) }));
    }

    #[test]
    fn pipe_parsing() {
        let data = b"/etc/a\\x20b 8\n/usr/x 1 extra\n";
        let tree = parse_pipe(std::io::BufReader::with_capacity(3, &data[..])).unwrap();
        assert_eq!(tree.total, 2);
        assert_eq!(tree.node(tree.find("/etc/a b").unwrap()).status, Some(8));
        assert_eq!(tree.node(tree.find("/usr/x").unwrap()).status, Some(1));
        assert!(parse_pipe("/etc/a 8\nbroken\n".as_bytes()).is_err());
        assert_eq!(parse_pipe("/a 1".as_bytes()).unwrap().total, 1);
        // Two names that are not UTF-8 are still two
        let tree = parse_pipe(&b"/note-\xff 1\n/note-\xfe 2\n/\xc3\xb1\\\\ 1\n"[..]).unwrap();
        assert_eq!(tree.changed_under("/", None), [r"/note-\xfe", r"/note-\xff", r"/ñ\\"]);
    }

    /// Snapper announces each item before trying, and ends well although some could not be restored.
    #[test]
    fn items_that_could_not_be_restored() {
        let mut undone = Undone::default();
        undone.add("failed to modify /a\nsomething else");
        undone.add("");
        undone.add("failed to delete /b");
        assert_eq!((undone.failed, undone.warnings.as_str()), (2, "failed to modify /a\nsomething else\nfailed to delete /b"));
    }

    fn p(s: &str, removes: bool) -> (Vec<u8>, bool) {
        (s.as_bytes().to_vec(), removes)
    }

    #[test]
    fn userdata_text() {
        let mut ud = HashMap::new();
        ud.insert("important".to_string(), "yes".to_string());
        ud.insert("b".to_string(), "two".to_string());
        ud.insert("a".to_string(), "one=1".to_string());
        assert_eq!(format_userdata(&ud).as_deref(), Some("a=one=1, b=two, important=yes"));
        assert_eq!(editable_userdata(&ud).as_deref(), Some("a=one=1, b=two"));
        let back = parse_userdata("a=one=1, b=two").unwrap();
        assert_eq!(back.get("a").map(String::as_str), Some("one=1"));
        assert_eq!(back.len(), 2);
        assert!(parse_userdata("").unwrap().is_empty());
        assert!(parse_userdata("no-equals").is_err());
        assert!(parse_userdata("=x").is_err());
        ud.insert("c".to_string(), "x,y".to_string());
        assert_eq!(format_userdata(&ud), None);
    }

    #[test]
    fn undo_plan() {
        // Few paths: a single call with arguments (snapper orders them)
        let small = plan_undo(vec![p("/a", false), p("/b\nc", true)]);
        assert_eq!(small, vec![UndoCall { file: vec![], args: vec![b"/a".to_vec(), b"/b\nc".to_vec()] }]);

        // Many paths: a file for the normal ones, arguments for the one with a line break
        let mut many: Vec<_> = (0..20_000).map(|i| p(&format!("/dir/file-{i:05}"), false)).collect();
        many.push(p("/odd\nname", false));
        let calls = plan_undo(many);
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].file.len(), 20_000);
        assert_eq!(calls[1].args, vec![b"/odd\nname".to_vec()]);

        // Many paths with line breaks: batches below the limit
        let nl: Vec<_> = (0..20_000).map(|i| p(&format!("/x\n{i}"), false)).collect();
        let calls = plan_undo(nl);
        assert!(calls.len() > 1);
        assert!(calls.iter().all(|c| c.file.is_empty() && c.args.iter().map(|a| a.len() + 1).sum::<usize>() <= ARGS_LIMIT));
        assert_eq!(calls.iter().map(|c| c.args.len()).sum::<usize>(), 20_000);
    }

    /// Order between calls: a folder being deleted goes after all of its
    /// contents, and one being created goes before, even across different calls.
    #[test]
    fn undo_plan_order() {
        let mut items = vec![p("/d", true), p("/d/a\nb", true), p("/n", false), p("/n/x\ny", false)];
        items.extend((0..20_000).map(|i| p(&format!("/d/f{i:05}"), true)));
        items.extend((0..20_000).map(|i| p(&format!("/n/f{i:05}"), false)));
        let calls = plan_undo(items);
        let seq: Vec<Vec<u8>> = calls.iter().flat_map(|c| c.file.iter().chain(&c.args).cloned()).collect();
        let pos = |s: &str| seq.iter().position(|x| x == s.as_bytes()).unwrap();
        assert!(pos("/d/a\nb") < pos("/d") && pos("/d/f00000") < pos("/d"));
        assert!(pos("/n") < pos("/n/x\ny") && pos("/n") < pos("/n/f00000"));
        assert!(pos("/d") < pos("/n"));
        // and no call mixes a file and arguments
        assert!(calls.iter().all(|c| c.file.is_empty() != c.args.is_empty()));
    }

    #[test]
    fn undo_paths_are_absolute_on_the_system() {
        assert_eq!(super::system_path("/srv/data", b"/docs/a"), b"/srv/data/docs/a");
        assert_eq!(super::system_path("/", b"/etc/a"), b"/etc/a");
        assert_eq!(super::system_path("/var/home/", b"/example/a"), b"/var/home/example/a");
    }

    #[test]
    fn undo_argv_order() {
        let (kind, argv) = undo_argv("root", 3, 0, UndoCall { file: vec![b"/etc/test".to_vec()], args: vec![] });
        assert_eq!(kind, "list");
        assert_eq!(argv, ["snapper", "-v", "-c", "root", "undochange", "3..0", "/etc/test"]);
    }

    #[test]
    fn undo_progress() {
        let mut p = UndoProgress::default();
        assert!(p.feed("create:1 modify:2 delete:3"));
        assert_eq!(p.total, 6);
        assert!(p.feed("modifying /etc/passwd"));
        assert!(!p.feed("something else"));
        assert_eq!((p.done, p.current.as_str()), (1, "/etc/passwd"));
    }

    /// With several calls, the total adds up all of them and never falls below what is done.
    #[test]
    fn undo_progress_calls() {
        let mut p = UndoProgress::default();
        p.feed("create:100 modify:0 delete:0");
        for i in 0..100 {
            p.feed(&format!("creating /a{i}"));
        }
        p.next_call();
        p.feed("create:0 modify:10 delete:0");
        assert_eq!((p.done, p.total), (100, 110));
        for i in 0..10 {
            p.feed(&format!("modifying /b{i}"));
        }
        assert!(p.done <= p.total);
    }

    /// With the total number of paths known, the percentage does not go back between batches.
    #[test]
    fn undo_progress_expected() {
        let mut p = UndoProgress { expected: 110, total: 110, ..Default::default() };
        p.feed("create:100 modify:0 delete:0");
        assert_eq!(p.total, 110);
        for i in 0..100 {
            p.feed(&format!("creating /a{i}"));
        }
        let before = p.done as f64 / p.total as f64;
        p.next_call();
        p.feed("create:0 modify:10 delete:0");
        assert_eq!(p.total, 110);
        assert!(p.done as f64 / p.total as f64 >= before);
    }
}
