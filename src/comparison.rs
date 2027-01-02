//! What the page of a snapshot is comparing and showing.

use std::cell::RefCell;
use std::rc::Rc;

use crate::changes;
use crate::snapper;

/// Lets a callback reach the refresh function that owns it, without a cycle.
pub(crate) type WeakRefresh = Rc<RefCell<Option<std::rc::Weak<dyn Fn()>>>>;

/// State of the changes view of a snapshot.
pub(crate) struct Browser {
    pub(crate) cfg: String,
    /// Old and new version of the comparison (0 = current system).
    pub(crate) a: u32,
    pub(crate) b: u32,
    /// The snapshots that can be chosen in the page, as they were when it was opened
    pub(crate) shown: Rc<snapper::Shown>,
    pub(crate) tree: Option<std::sync::Arc<changes::Tree>>,
    /// Mount points of the new version (b) and the old one (a).
    pub(crate) base_new: Option<String>,
    pub(crate) base_old: Option<String>,
    /// LVM: snapshots are separate filesystems, mounted only while they are read.
    pub(crate) separate: bool,
    /// LVM: type and size of the changed paths, read when comparing.
    pub(crate) cache: Option<std::sync::Arc<changes::MetaCache>>,
    pub(crate) path: String,
    pub(crate) filter: Option<changes::Class>,
    pub(crate) show_unchanged: bool,
    pub(crate) query: String,
    pub(crate) entries: Vec<changes::Entry>,
    /// Comparison in progress (discards stale results).
    pub(crate) generation: u64,
    /// Listing in progress (discards stale listings).
    pub(crate) list_generation: u64,
    /// Last listing applied on screen.
    pub(crate) shown_generation: u64,
    /// Which comparison (`generation`) the visible list belongs to. When a new
    /// comparison loads, the previous list stays on screen until it is
    /// listed again: meanwhile nothing can be restored from it.
    pub(crate) listed_for: u64,
    /// While the comparison is being recalculated nothing can be restored.
    pub(crate) busy: bool,
    /// Some comparison has already loaded (to keep the folder when changing it).
    pub(crate) loaded_once: bool,
    /// Selected paths (canonical forms)
    pub(crate) selected: std::collections::BTreeSet<String>,
    /// To reload the comparison after restoring something.
    pub(crate) on_restored: Option<std::rc::Weak<dyn Fn()>>,
}

impl Browser {
    /// The newest version first.
    pub(crate) fn tree(&self) -> Option<std::sync::Arc<changes::Tree>> {
        self.tree.clone()
    }

    pub(crate) fn filter(&self) -> Option<changes::Class> {
        self.filter
    }

    pub(crate) fn bases(&self) -> changes::Bases {
        changes::Bases { new: self.base_new.clone(), old: self.base_old.clone(), cache: self.cache.clone() }
    }

    /// The single check for any restore: there is a complete, up-to-date
    /// comparison, and it is the same one (`generation`) shown to the user.
    pub(crate) fn can_restore(&self, generation: u64) -> Result<(), &'static str> {
        if self.busy || self.tree.is_none() {
            return Err(crate::i18n::tr("Wait for the comparison to load"));
        }
        if self.generation != generation {
            return Err(crate::i18n::tr("The comparison has changed; open it again"));
        }
        // What is shown has to be the latest request: after changing
        // folder, filter or search, until the new listing arrives what is
        // on screen does not match what would be restored
        if self.listed_for != generation || self.shown_generation != self.list_generation {
            return Err(crate::i18n::tr("Wait for the list to update"));
        }
        Ok(())
    }
}

/// What happens to changes after #b when undoing the changes between #a and #b. Snapper
/// returns each file that changed between the two to its #a version, even if
/// it changed again afterwards: that is lost. Only the other files
/// stay as they are.
pub(crate) fn later_changes_note(a: u32, b: u32) -> String {
    crate::trf!("Snapshots #{a} and #{b} are unchanged. Files changed between #{a} and #{b} return to their version in #{a}, even if changed again after #{b}: those later changes are lost. Other files are not touched.", a = a, b = b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn browser(generation: u64, listed_for: u64) -> Browser {
        let tree = changes::Tree::build(&[snapper::FileChange { name: "/etc/x".into(), status: snapper::CREATED }]);
        Browser {
            cfg: "root".into(),
            a: 1,
            b: 2,
            shown: Default::default(),
            tree: Some(std::sync::Arc::new(tree)),
            base_new: None,
            base_old: None,
            separate: false,
            cache: None,
            path: "/".into(),
            filter: None,
            show_unchanged: true,
            query: String::new(),
            entries: Vec::new(),
            generation,
            list_generation: 1,
            shown_generation: 1,
            listed_for,
            busy: false,
            loaded_once: true,
            selected: Default::default(),
            on_restored: None,
        }
    }

    #[test]
    fn restore_needs_the_comparison_that_is_shown() {
        // The loaded comparison is 2, but the list from 1 is still on screen
        let b = browser(2, 1);
        assert!(b.can_restore(1).is_err(), "the old list");
        assert!(b.can_restore(2).is_err(), "the displayed list is not yet generation 2");
        // Already listed
        let b = browser(2, 2);
        assert!(b.can_restore(2).is_ok());
        assert!(b.can_restore(1).is_err(), "something opened with the previous comparison (properties, history)");
        // While recalculating, nothing
        let mut b = browser(2, 2);
        b.busy = true;
        assert!(b.can_restore(2).is_err());
        // Another folder, filter or search requested and not listed yet (also
        // without an active search): what is on screen is not what would be restored
        let mut b = browser(2, 2);
        b.list_generation = 2;
        assert!(b.can_restore(2).is_err());
        b.shown_generation = 2;
        assert!(b.can_restore(2).is_ok());
    }

    #[test]
    fn no_promise_about_later_changes() {
        let note = later_changes_note(3, 7);
        assert!(!note.contains("are preserved"));
        assert!(note.contains("are lost"));
    }
}
