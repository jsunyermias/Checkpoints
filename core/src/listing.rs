//! What the list says of each snapshot.

use std::collections::HashMap;

use crate::snapper::{self, Config, Snapshot};

/// Groups pre/post into a single entry, as `snapper list` does.
pub fn group(snaps: Vec<Snapshot>) -> Vec<(Snapshot, Option<Snapshot>)> {
    let numbers: std::collections::HashSet<u32> = snaps.iter().map(|s| s.number).collect();
    let mut posts: HashMap<u32, Snapshot> = snaps
        .iter()
        .filter(|s| s.kind == 2 && numbers.contains(&s.pre_number))
        .map(|s| (s.pre_number, s.clone()))
        .collect();

    let mut out: Vec<_> = snaps
        .into_iter()
        .filter(|s| s.number != 0) // 0 = current system
        .filter(|s| !(s.kind == 2 && numbers.contains(&s.pre_number)))
        .map(|s| {
            let post = if s.kind == 1 { posts.remove(&s.number) } else { None };
            (s, post)
        })
        .collect();
    out.sort_by_key(|(snapshot, _)| std::cmp::Reverse(snapshot.number));
    out
}

pub fn fmt_date(ts: i64) -> String {
    glib::DateTime::from_unix_local(ts)
        .ok()
        .and_then(|d| d.format("%e %b %Y, %H:%M").ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

pub fn fmt_user(uid: u32) -> String {
    if uid == 0 { "root".into() } else { format!("uid {uid}") }
}

pub fn numbers_label(pre: &Snapshot, post: &Option<Snapshot>) -> String {
    match post {
        Some(p) => format!("#{} → #{}", pre.number, p.number),
        None => format!("#{}", pre.number),
    }
}

pub fn title_of(pre: &Snapshot, post: &Option<Snapshot>) -> String {
    let d = if pre.description.is_empty() {
        post.as_ref().map(|p| p.description.as_str()).unwrap_or("")
    } else {
        pre.description.as_str()
    };
    if d.is_empty() { crate::i18n::tr("No description").into() } else { crate::changes::display(d) }
}

/// System mount points (from /proc/self/mountinfo, with the kernel's
/// octal escapes undone).
pub fn system_mount_points() -> std::collections::HashSet<std::path::PathBuf> {
    std::fs::read("/proc/self/mountinfo").map(|t| parse_mount_points(&t)).unwrap_or_default()
}

pub fn parse_mount_points(text: &[u8]) -> std::collections::HashSet<std::path::PathBuf> {
    text.split(|b| *b == b'\n')
        .filter_map(|line| line.split(|b| *b == b' ').nth(4))
        .map(snapper::mount_field)
        .collect()
}

/// Snapshots mounted as a separate filesystem (LVM, for example).
/// On Btrfs they do not need to be mounted, so they never show up here.
pub fn mounted_snapshots(subvolume: &str) -> std::collections::HashSet<u32> {
    snapshots_in(subvolume, &system_mount_points())
}

pub fn snapshots_in(subvolume: &str, mounts: &std::collections::HashSet<std::path::PathBuf>) -> std::collections::HashSet<u32> {
    let base = std::path::Path::new(subvolume).join(".snapshots");
    mounts
        .iter()
        .filter_map(|m| {
            let rest = m.strip_prefix(&base).ok()?;
            let mut parts = rest.iter();
            let n = parts.next()?.to_str()?.parse().ok()?;
            (parts.next()? == "snapshot" && parts.next().is_none()).then_some(n)
        })
        .collect()
}

/// Text and explanation for the row of these snapshots, if the system starts from one.
pub fn boot_mark(boot: snapper::Boot, numbers: &[u32]) -> Option<(String, String)> {
    use crate::i18n::tr;
    let has = |n: Option<u32>| n.is_some_and(|n| numbers.contains(&n));
    let marks: Vec<(&'static str, &'static str)> = [
        (has(boot.active), tr("Active"), tr("The system is running from this snapshot")),
        (has(boot.default), tr("Default"), tr("The system will start from this snapshot after restarting")),
    ]
    .into_iter().filter(|m| m.0).map(|m| (m.1, m.2)).collect();
    let join = |f: fn(&(&'static str, &'static str)) -> &'static str, by: &str| marks.iter().map(f).collect::<Vec<_>>().join(by);
    (!marks.is_empty()).then(|| (join(|m| m.0, " · "), join(|m| m.1, "\n")))
}

/// Only with Btrfs quotas set up (QGROUP), the only case where snapper can tell it.
pub fn has_quota(config: &snapper::Config) -> bool {
    config.is_btrfs()
        && config.attrs.get("QGROUP").is_some_and(|q| !q.trim().is_empty())
}

/// Whether the description of a snapshot has the text that is being searched.
pub fn found(query: &str, title: &str) -> bool {
    title.to_lowercase().contains(&query.trim().to_lowercase())
}

/// The snapshot `number` as the list shows it: a pre and its post together.
pub fn with_its_pair(snaps: &[Snapshot], number: u32) -> Option<(Snapshot, Option<Snapshot>)> {
    let find = |number: u32| snaps.iter().find(|s| s.number == number);
    let asked = find(number)?;
    let pre = if asked.kind == 2 { find(asked.pre_number).unwrap_or(asked) } else { asked };
    let post = snaps.iter().find(|s| pre.kind == 1 && s.kind == 2 && s.pre_number == pre.number);
    Some((pre.clone(), post.cloned()))
}

/// Are they the same configurations (name and subvolume, in the same order)?
pub fn same_configs(old: &[snapper::Config], new: &[snapper::Config]) -> bool {
    old.len() == new.len() && old.iter().zip(new).all(|(a, b)| a.name == b.name && a.subvolume == b.subvolume)
}

/// The “pre” snapshots without a “post”, which can be closed.
pub fn open_pres(snaps: &[Snapshot]) -> Vec<Snapshot> {
    let closed: std::collections::HashSet<u32> = snaps.iter().filter(|s| s.kind == 2).map(|s| s.pre_number).collect();
    snaps.iter().filter(|s| s.kind == 1 && !closed.contains(&s.number)).cloned().collect()
}

/// Drops the names that no longer exist; says whether there were any.
pub fn forget_missing(hidden: &mut std::collections::BTreeSet<String>, configs: &[Config]) -> bool {
    let before = hidden.len();
    hidden.retain(|n| configs.iter().any(|c| c.name == *n));
    hidden.len() != before
}

/// The configuration to open: `wanted` if it is shown or else the first shown.
pub fn visible_choice(
    configs: &[Config], hidden: &std::collections::BTreeSet<String>, show_hidden: bool, wanted: Option<&str>,
) -> Option<usize> {
    let shown = |c: &Config| show_hidden || !hidden.contains(&c.name);
    configs.iter().position(|c| Some(c.name.as_str()) == wanted && shown(c)).or_else(|| configs.iter().position(shown))
}

/// Confirmation and `snapper cleanup ALGORITHM` on `cfg`.
/// What an algorithm deletes, for the question.
pub fn cleanup_subject(algo: &str) -> &'static str {
    match algo {
        "number" => crate::i18n::tr("snapshots with “By number” cleanup that exceed the number limits"),
        "timeline" => crate::i18n::tr("timeline snapshots that exceed the hourly, daily, monthly and yearly limits"),
        _ => crate::i18n::tr("pre/post pairs with “If unchanged” cleanup that have no changes"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snapshot_asked_for_brings_its_pair() {
        let snap = |number, kind, pre_number| Snapshot { subvolume: "/".into(),
            number, kind, pre_number, date: 0, user: 0, description: String::new(), cleanup: String::new(), userdata: Default::default(),
        };
        let snaps = [snap(1, 0, 0), snap(2, 1, 0), snap(3, 2, 2), snap(4, 2, 9)];
        let numbers = |n| with_its_pair(&snaps, n).map(|(pre, post)| (pre.number, post.map(|p| p.number)));
        assert_eq!([1, 2, 3, 4, 5].map(numbers), [Some((1, None)), Some((2, Some(3))), Some((2, Some(3))), Some((4, None)), None]);
    }

    #[test]
    fn f5_rebuilds_the_panel_only_if_configs_changed() {
        let c = |n: &str, sub: &str| snapper::Config { name: n.into(), subvolume: sub.into(), attrs: Default::default() };
        let a = vec![c("root", "/"), c("home", "/home")];
        assert!(same_configs(&a, &[c("root", "/"), c("home", "/home")]));
        assert!(!same_configs(&a, &[c("root", "/")]));
        assert!(!same_configs(&a, &[c("root", "/"), c("data", "/srv")]));
        assert!(!same_configs(&a, &[c("root", "/"), c("home", "/other")]));
    }

    #[test]
    fn mounted_snapshot_detection() {
        let info = b"36 25 0:32 / / rw - btrfs /dev/sda2 rw\n\
90 36 253:3 / /srv/my\\040data/.snapshots/5/snapshot ro - ext4 /dev/vg/snap5 ro\n\
91 36 253:4 / /srv/my\\040data/.snapshots/7/other ro - ext4 /dev/vg/x ro\n\
92 36 253:5 / /srv/my\\040data/.snapshots/x/snapshot ro - ext4 /dev/vg/y ro\n";
        let mounts = parse_mount_points(info);
        assert!(mounts.contains(std::path::Path::new("/srv/my data/.snapshots/5/snapshot")));
        let found = snapshots_in("/srv/my data", &mounts);
        assert_eq!(found.into_iter().collect::<Vec<_>>(), vec![5]);
        assert!(snapshots_in("/", &mounts).is_empty());
    }

    fn snap(number: u32, kind: u16, pre_number: u32) -> Snapshot {
        Snapshot { subvolume: "/".into(), number, kind, pre_number, date: 0, user: 0,
            description: String::new(), cleanup: String::new(), userdata: Default::default() }
    }

    #[test]
    fn pairs_are_one_entry_newest_first() {
        // 0 is the current system; 5 lost its pre, and 6 has no post yet
        let snaps = vec![snap(0, 0, 0), snap(1, 0, 0), snap(2, 1, 0), snap(3, 2, 2), snap(5, 2, 4), snap(6, 1, 0)];
        assert_eq!(open_pres(&snaps).iter().map(|s| s.number).collect::<Vec<_>>(), [6]);
        let entries: Vec<_> = group(snaps).into_iter().map(|(s, post)| (s.number, post.map(|p| p.number))).collect();
        assert_eq!(entries, [(6, None), (5, None), (2, Some(3)), (1, None)]);
    }

    #[test]
    fn texts_of_a_row() {
        let (mut pre, mut post) = (snap(2, 1, 0), snap(3, 2, 2));
        assert_eq!((numbers_label(&pre, &None), numbers_label(&pre, &Some(post.clone()))), ("#2".into(), "#2 → #3".into()));
        assert_eq!(title_of(&pre, &None), "No description");
        post.description = "after".into();
        assert_eq!(title_of(&pre, &Some(post.clone())), "after");
        pre.description = "Before".into();
        assert_eq!(title_of(&pre, &Some(post)), "Before");
        assert!(found(" bef ", "Before") && found("", "x") && !found("after", "Before"));
    }

    #[test]
    fn which_snapshot_the_system_starts_from() {
        let boot = snapper::Boot { active: Some(3), default: Some(7) };
        assert_eq!(boot_mark(boot, &[2, 3]).unwrap().0, "Active");
        assert_eq!(boot_mark(boot, &[7]).unwrap().0, "Default");
        assert_eq!(boot_mark(boot, &[3, 7]).unwrap().0, "Active · Default");
        assert!(boot_mark(boot, &[1]).is_none());
    }

    #[test]
    fn hidden_configurations() {
        let c = |n: &str| Config { name: n.into(), subvolume: "/".into(), attrs: Default::default() };
        let configs = [c("root"), c("home"), c("srv")];
        let mut hidden = std::collections::BTreeSet::from(["root".to_string(), "gone".to_string()]);
        assert!(forget_missing(&mut hidden, &configs));
        assert!(!forget_missing(&mut hidden, &configs));
        assert_eq!(hidden.iter().collect::<Vec<_>>(), ["root"]);
        // The first one that is shown, unless the one asked for is
        assert_eq!(visible_choice(&configs, &hidden, false, None), Some(1));
        assert_eq!(visible_choice(&configs, &hidden, false, Some("srv")), Some(2));
        assert_eq!(visible_choice(&configs, &hidden, false, Some("root")), Some(1));
        assert_eq!(visible_choice(&configs, &hidden, true, Some("root")), Some(0));
        hidden.extend(["home".to_string(), "srv".to_string()]);
        assert_eq!(visible_choice(&configs, &hidden, false, None), None);
    }
}
