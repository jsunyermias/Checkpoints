//! Changes to the snapshots themselves: their data, and deleting them.

use std::collections::HashMap;

use crate::snapper::{self, Snapshot};

/// What the user changed in “Edit snapshot” (`None`: not
/// touched). The description and the user data belong to the “pre”; the
/// cleanup and “Important”, to both snapshots of a pair.
#[derive(Default)]
pub(crate) struct SnapshotEdit {
    pub(crate) description: Option<String>,
    pub(crate) cleanup: Option<String>,
    pub(crate) important: Option<bool>,
    /// Only the keys that were changed. `None`: deleted.
    pub(crate) userdata: Option<HashMap<String, Option<String>>>,
}

/// What to change in `old` to have `new`.
pub(crate) fn userdata_changes(old: &HashMap<String, String>, new: &HashMap<String, String>) -> HashMap<String, Option<String>> {
    let gone = old.keys().filter(|k| !new.contains_key(*k)).map(|k| (k.clone(), None));
    let set = new.iter().filter(|(k, v)| old.get(*k) != Some(*v)).map(|(k, v)| (k.clone(), Some(v.clone())));
    gone.chain(set).collect()
}

impl SnapshotEdit {
    /// Only what the user changed; the rest is taken from the snapshot
    /// as it is now (it may have changed elsewhere while the dialog was open).
    /// `userdata` is the text, if it could be edited. Nothing if it is not valid.
    pub(crate) fn of(shown: &Snapshot, description: &str, cleanup: &str, important: bool, userdata: Option<&str>) -> Option<Self> {
        // If the field was not touched, the data stays as is (without
        // going through the text, which would trim spaces at the ends)
        let before = snapper::editable_userdata(&shown.userdata);
        let userdata = match userdata.filter(|u| Some(*u) != before.as_deref()) {
            Some(text) => {
                let before = before.as_deref().and_then(|t| snapper::parse_userdata(t).ok()).unwrap_or_default();
                Some(userdata_changes(&before, &snapper::parse_userdata(text).ok()?))
            }
            None => None,
        };
        Some(Self {
            // Snapper expects escaped text (like file names)
            description: (description != crate::changes::display(&shown.description))
                .then(|| crate::changes::escape(description.as_bytes())),
            cleanup: (cleanup != shown.cleanup).then(|| cleanup.to_owned()),
            important: (important != is_important(shown)).then_some(important),
            userdata,
        })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.description.is_none() && self.cleanup.is_none() && self.important.is_none() && self.userdata.is_none()
    }
}

/// Saves `edit`, and whether they are `read_only`, on each snapshot (as it was shown and whether it is the
/// “pre”): once all are known to be the same, reads each again right before and changes only what was edited. Used by the “Edit”
/// dialog and by the cleanup change (of one or several), which hold the configuration meanwhile.
pub(crate) async fn save_edit(
    proxy: &snapper::SnapperProxy<'static>,
    cfg: &str,
    snaps: &[(Snapshot, bool)],
    edit: &SnapshotEdit,
    read_only: Option<bool>,
) -> zbus::Result<()> {
    let mut only = None;
    if let [(shown, _)] = snaps {
        only = Some(snapper::still_there(proxy, cfg, shown).await?);
    } else {
        let all: Vec<&Snapshot> = snaps.iter().map(|(shown, _)| shown).collect();
        snapper::still_those(proxy, cfg, &all).await?;
    }
    for (shown, is_pre) in snaps {
        let fresh = match only.take() {
            Some(fresh) => fresh,
            None => snapper::fresh(proxy, cfg, shown).await?,
        };
        let (d, c, userdata) = merge_edit(&fresh, edit, *is_pre);
        if (&d, &c, &userdata) != (&fresh.description, &fresh.cleanup, &fresh.userdata) {
            let userdata = snapper::to_wire(&userdata);
            proxy.set_snapshot(cfg, shown.number, &d, &c, snapper::borrowed(&userdata)).await?;
        }
    }
    // Last, so that nothing else can fail with only some of them unprotected
    if let Some(read_only) = read_only {
        // Those changed here: another program may have done it before with the others
        let mut changed: Vec<&Snapshot> = Vec::new();
        for (shown, _) in snaps {
            let set = async {
                if snapper::is_read_only(proxy, cfg, shown).await? != read_only {
                    proxy.set_snapshot_read_only(cfg, shown.number, read_only).await?;
                    changed.push(shown);
                }
                Ok::<_, zbus::Error>(())
            };
            if let Err(e) = set.await {
                let mut message = snapper::describe_error(&e);
                for done in changed {
                    let undone = async {
                        if snapper::is_read_only(proxy, cfg, done).await? == read_only {
                            proxy.set_snapshot_read_only(cfg, done.number, !read_only).await?;
                        }
                        Ok::<_, zbus::Error>(())
                    };
                    if undone.await.is_err() && !read_only {
                        message.push_str(&format!("\n{}", crate::trf!("Snapshot #{n} is now writable", n = done.number)));
                    }
                }
                return Err(zbus::Error::Failure(message));
            }
        }
    }
    Ok(())
}

/// What is saved on a freshly read snapshot (`fresh`): what the
/// user changed and, for the rest, what it has now (not what it had when
/// the dialog opened, which may have changed elsewhere). Returns description, cleanup
/// and user data.
pub(crate) fn merge_edit(fresh: &Snapshot, edit: &SnapshotEdit, is_pre: bool) -> (String, String, HashMap<String, String>) {
    let description = match (&edit.description, is_pre) {
        (Some(d), true) => d.clone(),
        _ => fresh.description.clone(),
    };
    let cleanup = edit.cleanup.clone().unwrap_or_else(|| fresh.cleanup.clone());
    let mut userdata = fresh.userdata.clone();
    for (key, value) in edit.userdata.iter().filter(|_| is_pre).flatten() {
        match value {
            Some(value) => userdata.insert(key.clone(), value.clone()),
            None => userdata.remove(key),
        };
    }
    match edit.important {
        Some(true) => {
            userdata.insert("important".into(), "yes".into());
        }
        Some(false) => {
            userdata.remove("important");
        }
        None => {}
    }
    (description, cleanup, userdata)
}

/// The same without a window that could be doing something else with them.
pub(crate) async fn delete_shown(cfg: &str, shown: &[Snapshot]) -> Result<String, String> {
    let (proxy, _held) = snapper::hold(cfg).await?;
    let index = |list: Vec<Snapshot>| list.into_iter().map(|s| (s.number, s)).collect::<std::collections::HashMap<_, _>>();
    let Some(subvolume) = shown.first().map(|s| s.subvolume.clone()) else { return Ok(String::new()) };
    let list = index(snapper::list(&proxy, cfg, &subvolume).await.map_err(|e| snapper::describe_error(&e))?);
    if !shown.iter().all(|s| list.get(&s.number) == Some(s)) {
        return Err(snapper::explain("refused\0changed"));
    }
    let numbers: Vec<u32> = shown.iter().map(|s| s.number).collect();
    let failed = proxy.delete_snapshots(cfg, &numbers).await.err().map(|e| snapper::describe_error(&e));
    let Ok(list) = snapper::list(&proxy, cfg, &subvolume).await else {
        return match failed {
            Some(e) => Err(e),
            None => Ok(crate::i18n::tr("Snapper accepted the deletion, but the result could not be verified; reload the list").into()),
        };
    };
    let list = index(list);
    let remaining: Vec<String> = shown.iter().filter(|s| list.get(&s.number).is_some_and(|l| l.is_same(s))).map(|s| format!("#{}", s.number)).collect();
    let deleted = shown.len() - remaining.len();
    if remaining.is_empty() {
        return Ok(crate::trnf!("{n} snapshot deleted", "{n} snapshots deleted", deleted, n = deleted));
    }
    let partly = crate::trf!("Deleted {deleted} of {arg0}; snapper did not delete {arg1} (they may be in use or protected)", deleted = deleted, arg0 = shown.len(), arg1 = remaining.join(", "));
    match failed {
        Some(e) if deleted == 0 => Err(e),
        Some(e) => Ok(format!("{partly}: {e}")),
        None => Ok(partly),
    }
}

pub(crate) fn is_important(snapshot: &Snapshot) -> bool {
    snapshot.userdata.get("important").is_some_and(|v| v == "yes")
}

/// What a new snapshot is made from.
pub(crate) enum From<'a> {
    /// The system as it is now, read-only or not
    Now { read_only: bool },
    Snapshot { source: &'a Snapshot, read_only: bool },
    /// The system before some changes, to be closed with a “post”
    Before,
    After { pre: &'a Snapshot },
}

/// Creates a snapshot, if the configuration and the snapshot that is used still are those that were shown.
pub(crate) async fn create(
    cfg: &str, subvolume: &str, from: From<'_>, description: &str, algo: &str, userdata: &HashMap<String, String>,
) -> Result<u32, String> {
    let describe = |e| snapper::describe_error(&e);
    let (proxy, _held) = snapper::hold(cfg).await?;
    snapper::check_config(&proxy, cfg, subvolume).await?;
    if let From::Snapshot { source: used, .. } | From::After { pre: used } = from {
        snapper::still_there(&proxy, cfg, used).await.map_err(describe)?;
    }
    let text = crate::changes::escape(description.as_bytes());
    let ud = snapper::to_wire(userdata);
    let ud = snapper::borrowed(&ud);
    match from {
        From::Before => proxy.create_pre_snapshot(cfg, &text, algo, ud).await,
        From::After { pre } => proxy.create_post_snapshot(cfg, pre.number, &text, algo, ud).await,
        // The usual call, which old versions of snapperd also have
        From::Now { read_only: true } => proxy.create_single_snapshot(cfg, &text, algo, ud).await,
        From::Now { read_only: false } => {
            return proxy.create_single_snapshot_v2(cfg, 0, false, &text, algo, ud).await.map_err(|e| {
                if snapper::is_unknown_method(&e) {
                    crate::i18n::tr("This version of snapper does not support creating writable snapshots").into()
                } else {
                    describe(e)
                }
            });
        }
        From::Snapshot { source, read_only } => {
            proxy.create_single_snapshot_v2(cfg, source.number, read_only, &text, algo, ud).await
        }
    }
    .map_err(describe)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(number: u32, description: &str, cleanup: &str, ud: &[(&str, &str)]) -> Snapshot {
        Snapshot {
            subvolume: "/".into(),
            number,
            kind: 0,
            pre_number: 0,
            date: 0,
            user: 0,
            description: description.into(),
            cleanup: cleanup.into(),
            userdata: ud.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        }
    }

    #[test]
    fn editing_the_data_keeps_important() {
        let fresh = snap(1, "", "number", &[("important", "yes"), ("tag", "one")]);
        let shown = snapper::parse_userdata("tag=one").unwrap();
        let edit = |important, text| SnapshotEdit {
            important, userdata: Some(userdata_changes(&shown, &snapper::parse_userdata(text).unwrap())), ..Default::default()
        };
        let after = |edit| merge_edit(&fresh, &edit, true).2;
        assert_eq!(after(edit(None, "tag=two")), snap(1, "", "", &[("important", "yes"), ("tag", "two")]).userdata);
        assert!(!after(edit(Some(false), "tag=two")).contains_key("important"));
        assert_eq!(after(edit(None, "important=no"))["important"], "no");
        // Someone else added a key and changed another meanwhile
        let fresh = snap(1, "", "", &[("by", "zypper"), ("old", "2"), ("tag", "one")]);
        let edit = SnapshotEdit { userdata: Some(userdata_changes(&shown, &HashMap::new())), ..Default::default() };
        assert_eq!(merge_edit(&fresh, &edit, true).2, snap(1, "", "", &[("by", "zypper"), ("old", "2")]).userdata);
    }

    #[test]
    fn edit_keeps_what_was_not_touched() {
        // Changed elsewhere while the dialog was open: another description on the “post”,
        // another cleanup and other user data
        let post = snap(8, "new post", "timeline", &[("by", "zypper")]);
        // Only “Important” was touched
        let edit = SnapshotEdit { important: Some(true), ..Default::default() };
        let (d, c, ud) = merge_edit(&post, &edit, false);
        assert_eq!((d.as_str(), c.as_str()), ("new post", "timeline"));
        assert_eq!(ud.get("by").map(String::as_str), Some("zypper"));
        assert_eq!(ud.get("important").map(String::as_str), Some("yes"));
        // The edited description and data belong to the “pre”; the cleanup, to both
        let pre = snap(7, "before", "number", &[("a", "1")]);
        let edit = SnapshotEdit {
            description: Some("other".into()),
            cleanup: Some("timeline".into()),
            userdata: Some([("b".to_string(), Some("2".to_string())), ("a".to_string(), None)].into()),
            ..Default::default()
        };
        let (d, c, ud) = merge_edit(&pre, &edit, true);
        assert_eq!((d.as_str(), c.as_str()), ("other", "timeline"));
        assert_eq!(ud.keys().collect::<Vec<_>>(), ["b"]);
        let (d, c, ud) = merge_edit(&post, &edit, false);
        assert_eq!((d.as_str(), c.as_str()), ("new post", "timeline"));
        assert_eq!(ud.get("by").map(String::as_str), Some("zypper"));
        // Changing only the cleanup (context menu, or several at once): the rest,
        // as it is now
        let edit = SnapshotEdit { cleanup: Some("number".into()), ..Default::default() };
        let (d, c, ud) = merge_edit(&post, &edit, false);
        assert_eq!((d.as_str(), c.as_str()), ("new post", "number"));
        assert_eq!(ud, post.userdata);
        let (d, _, ud) = merge_edit(&pre, &edit, true);
        assert_eq!(d, "before");
        assert_eq!(ud, pre.userdata);
        // With nothing touched, nothing is saved
        assert!(SnapshotEdit::default().is_empty());
    }

    #[test]
    fn only_what_was_changed_in_the_dialog() {
        let shown = snap(3, "a\\x0ab", "number", &[("important", "yes"), ("tag", " one")]);
        let (description, userdata) = (crate::changes::display(&shown.description), snapper::editable_userdata(&shown.userdata).unwrap());
        let of = |d: &str, c, i, u| SnapshotEdit::of(&shown, d, c, i, u);
        // Nothing touched, or the data could not be edited
        assert!(of(&description, "number", true, Some(&userdata)).unwrap().is_empty());
        assert!(of(&description, "number", true, None).unwrap().is_empty());
        let edit = of("new\\name", "", false, Some("other=2")).unwrap();
        assert_eq!(edit.description, Some(crate::changes::escape(b"new\\name")));
        assert_eq!((edit.cleanup.as_deref(), edit.important), (Some(""), Some(false)));
        assert_eq!(edit.userdata, Some([("tag".to_string(), None), ("other".to_string(), Some("2".to_string()))].into()));
        assert!(of(&description, "number", true, Some("no value")).is_none());
    }
}
