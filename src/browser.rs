//! Browser for the changes of a snapshot (in the style of Back In Time).

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::changes;
use crate::props::open_props;
use crate::settings;
use crate::snapper::{self, SnapperProxy, Snapshot};
use crate::window::{confirm_delete, numbers_label, Ui};

/// Lets a callback reach the refresh function that owns it, without a cycle.
type WeakRefresh = Rc<RefCell<Option<std::rc::Weak<dyn Fn()>>>>;

/// State of the changes view of a snapshot.
pub(crate) struct Browser {
    pub(crate) cfg: String,
    /// Old and new version of the comparison (0 = current system).
    pub(crate) a: u32,
    pub(crate) b: u32,
    /// The snapshots that can be chosen in the page, as they were when it was opened
    pub(crate) shown: Rc<snapper::Shown>,
    tree: Option<std::sync::Arc<changes::Tree>>,
    /// Mount points of the new version (b) and the old one (a).
    pub(crate) base_new: Option<String>,
    pub(crate) base_old: Option<String>,
    /// LVM: snapshots are separate filesystems, mounted only while they are read.
    pub(crate) separate: bool,
    /// LVM: type and size of the changed paths, read when comparing.
    cache: Option<std::sync::Arc<changes::MetaCache>>,
    path: String,
    filter: Option<changes::Class>,
    show_unchanged: bool,
    query: String,
    entries: Vec<changes::Entry>,
    /// Comparison in progress (discards stale results).
    pub(crate) generation: u64,
    /// Listing in progress (discards stale listings).
    list_generation: u64,
    /// Last listing applied on screen.
    shown_generation: u64,
    /// Which comparison (`generation`) the visible list belongs to. When a new
    /// comparison loads, the previous list stays on screen until it is
    /// listed again: meanwhile nothing can be restored from it.
    pub(crate) listed_for: u64,
    /// While the comparison is being recalculated nothing can be restored.
    busy: bool,
    /// Some comparison has already loaded (to keep the folder when changing it).
    loaded_once: bool,
    /// Selected paths (canonical forms)
    selected: std::collections::BTreeSet<String>,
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

    fn bases(&self) -> changes::Bases {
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

/// How a restore ended.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Restored {
    /// Finished (perhaps with snapper warnings).
    Done,
    /// Failed, in all or in some items, but it may have changed files: recalculate.
    Partial,
    /// Did not touch anything (cancelled, locked…).
    Nothing,
}

impl Restored {
    /// Whether the current system may have changed (to recalculate the comparison).
    pub(crate) fn touched(self) -> bool {
        self != Restored::Nothing
    }
}

/// Runs `snapper -v undochange` with exactly the `paths` the user was shown (canonical form), and
/// reports progress in the operations indicator. `removes` says which ones it will delete, and `shown`
/// which snapshots were compared.
pub(crate) async fn restore_with_progress(
    ui: &Rc<Ui>,
    cfg: &str,
    a: u32,
    b: u32,
    shown: &snapper::Shown,
    paths: &[String],
    removes: impl Fn(&str) -> bool,
) -> Restored {
    // One destructive operation at a time per configuration
    let Some(_lock) = crate::window::lock_config(ui, cfg) else {
        return Restored::Nothing;
    };
    let (proxy, _held) = match snapper::hold(cfg).await {
        Ok(held) => held,
        Err(e) => {
            ui.toast(&e);
            return Restored::Nothing;
        }
    };
    if let Err(e) = shown.check(&proxy, cfg).await {
        ui.toast(&snapper::describe_error(&e));
        return Restored::Nothing;
    }
    let items: Vec<snapper::UndoItem> =
        paths.iter().map(|p| snapper::UndoItem { path: p.clone(), removes: removes(p) }).collect();
    restore_locked(ui, cfg, a, b, shown, &items).await
}

async fn restore_locked(ui: &Rc<Ui>, cfg: &str, a: u32, b: u32, shown: &snapper::Shown, items: &[snapper::UndoItem]) -> Restored {
    let paths: Vec<&str> = items.iter().map(|i| i.path.as_str()).collect();
    let title = if paths.len() == 1 {
        crate::trf!("Restoring {arg0}", arg0 = changes::display(paths[0].rsplit('/').next().unwrap_or(paths[0])))
    } else {
        crate::trf!("Restoring {arg0} items to #{a}", arg0 = paths.len(), a = a)
    };
    let op = ui.ops.start(&title);

    let mut done = 0;
    // LVM: snapper mounts them too, but does not notice if it cannot read them, and by then it would
    // already have deleted the new files
    let separate = is_separate(ui, cfg);
    let mounted = if separate {
        let Some(proxy) = ui.proxy() else {
            op.failed(crate::i18n::tr("Could not read snapshots"));
            return Restored::Nothing;
        };
        match mount_for_read(&proxy, cfg, shown, &[a, b]).await {
            Ok(mounted) => Some((proxy, mounted)),
            Err(e) => {
                op.failed(&snapper::describe_error(&e));
                return Restored::Nothing;
            }
        }
    } else {
        None
    };
    let res = snapper::undo_change(cfg, shown, a, b, items, |p| {
        op.progress(p.done, p.total, &p.current);
        done = p.done;
    })
    .await;
    if let Some((proxy, mounted)) = mounted {
        release(&proxy, cfg, mounted).await;
    }

    match res {
        Ok(mut undone) if undone.failed > 0 => {
            undone.failed = undone.failed.min(done);
            op.failed_with(&crate::trf!("Not restored: {failed} of {done}", failed = undone.failed, done = done), &undone.warnings);
            Restored::Partial
        }
        Ok(undone) if undone.warnings.is_empty() => {
            op.done(&crate::trf!("{done} items restored", done = done));
            Restored::Done
        }
        Ok(undone) => {
            op.warning(&crate::trf!("{done} items restored, with warnings", done = done), &undone.warnings);
            Restored::Done
        }
        Err(e) if e.touched => {
            op.failed_with(
                &crate::trf!("Restoration incomplete: {arg0}. Some files may already have been restored ({done} items processed); review the changes before retrying.", arg0 = e.message, done = done),
                &e.warnings,
            );
            Restored::Partial
        }
        Err(e) => {
            op.failed(&e.message);
            Restored::Nothing
        }
    }
}

/// Warning for the restore dialogs if #a or #b are writable: their
/// contents may have changed after the comparison was calculated. Empty otherwise.
pub(crate) async fn writable_note(ui: &Rc<Ui>, cfg: &str, a: u32, b: u32) -> String {
    let Some(proxy) = ui.proxy() else { return String::new() };
    let mut writable = Vec::new();
    for n in [a, b] {
        // #0 is the current system; if snapperd cannot answer, no warning is shown
        if n != 0 && proxy.is_snapshot_read_only(cfg, n).await == Ok(false) {
            writable.push(format!("#{n}"));
        }
    }
    match writable.len() {
        0 => String::new(),
        1 => crate::trf!("\n\nSnapshot {arg0} is writable: it may have changed since the comparison was calculated. If it has changed, reopen the comparison before restoring.", arg0 = writable[0]),
        _ => crate::trf!("\n\nSnapshots {arg0} are writable: they may have changed since the comparison was calculated. If they have changed, reopen the comparison before restoring.", arg0 = writable.join(crate::i18n::tr(" and "))),
    }
}

/// Confirmation and restore of `paths` (canonical forms) in the current
/// comparison. Every restore in the browser goes through here.
/// `generation`: the comparison `paths` come from (the one the user saw).
pub(crate) fn confirm_restore(ui: &Rc<Ui>, st: &Rc<RefCell<Browser>>, generation: u64, paths: Vec<String>, scope: String) {
    confirm_restore_then(ui, st, generation, paths, scope, None);
}

/// Same, with something to do if the restore finishes successfully.
pub(crate) fn confirm_restore_then(
    ui: &Rc<Ui>,
    st: &Rc<RefCell<Browser>>,
    generation: u64,
    paths: Vec<String>,
    scope: String,
    on_done: Option<Rc<dyn Fn()>>,
) {
    let (cfg, a, b, on_restored, tree, base, separate) = {
        let s = st.borrow();
        if let Err(msg) = s.can_restore(generation) {
            return ui.toast(msg);
        }
        let Some(tree) = s.tree() else { return };
        (s.cfg.clone(), s.a, s.b, s.on_restored.clone(), tree, s.base_old.clone(), s.separate)
    };
    if paths.is_empty() {
        return ui.toast(crate::i18n::tr("There are no changes to restore here"));
    }
    let (ui, st) = (ui.clone(), st.clone());
    glib::spawn_future_local(async move {
        let to = if b == 0 {
            crate::trf!("will return to their state in #{a}", a = a)
        } else {
            crate::trf!("will return to their state in #{a} (changes made between #{a} and #{b} will be undone)", a = a, b = b)
        };
        let heading = crate::trnf!("Restore {n} item?", "Restore {n} items?", paths.len(), n = paths.len());
        let dialog = adw::AlertDialog::new(
            Some(&heading),
            Some(&crate::trf!("Files on the current system in the {arg0} will be modified. Items {scope} {to}.{arg1}", arg0 = volume_label(&ui, &cfg), scope = scope, to = to, arg1 = writable_note(&ui, &cfg, a, b).await)),
        );
        dialog.set_extra_child(Some(&crate::history::changes_box(tree.clone(), Some(paths.clone())).await));
        dialog.add_responses(&[("cancel", crate::i18n::tr("_Cancel")), ("elsewhere", crate::i18n::tr("Restore to another folder…")), ("restore", crate::i18n::tr("_Restore"))]);
        let shown = tree.shown.clone();
        // What the restore will delete: whatever did not exist in #a
        let removes = move |p: &str| {
            tree.find(p).and_then(|i| tree.node(i).status).is_some_and(|s| s & snapper::CREATED != 0)
        };
        let existing: Vec<String> = paths.iter().filter(|p| !removes(p)).cloned().collect();
        dialog.set_response_enabled("elsewhere", base.is_some() && !existing.is_empty());
        dialog.set_response_appearance("restore", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let answer = dialog.choose_future(Some(&ui.window)).await;
        if answer == "cancel" {
            return;
        }
        // The comparison may have changed while the dialog was open
        if let Err(msg) = st.borrow().can_restore(generation) {
            return ui.toast(msg);
        }
        match (answer.as_str(), base) {
            ("restore", _) => {}
            ("elsewhere", Some(base)) => {
                let source = crate::elsewhere::Source { config: cfg, number: a, shown, base, separate };
                return crate::elsewhere::restore(&ui, source, existing).await;
            }
            _ => return,
        }
        let result = restore_with_progress(&ui, &cfg, a, b, &shown, &paths, removes).await;
        if result == Restored::Done {
            if let Some(f) = on_done {
                f();
            }
        }
        // Also after a partial failure: the comparison is no longer the previous one
        if result.touched()
            && b == 0 {
                if let Some(f) = on_restored.and_then(|w| w.upgrade()) {
                    f();
                }
            }
    });
}

/// Context menu of a file or folder (browser and changelog).
/// `generation`: the comparison `e` comes from (the list or the changelog).
/// `complete` gets the menu of the entry each time it opens, to add to it or replace it.
pub(crate) fn attach_entry_menu(
    widget: &impl IsA<gtk::Widget>, ui: &Rc<Ui>, st: &Rc<RefCell<Browser>>, e: &changes::Entry, generation: u64,
    complete: impl Fn(gio::Menu) -> gio::Menu + 'static,
) {
    let group = gio::SimpleActionGroup::new();
    let add = |name: &str, enabled: bool, f: Box<dyn Fn()>| {
        let a = gio::SimpleAction::new(name, None);
        a.set_enabled(enabled);
        a.connect_activate(move |_, _| f());
        group.add_action(&a);
    };
    let changed = e.changed();
    {
        let (ui, st, e) = (ui.clone(), st.clone(), e.clone());
        add("props", true, Box::new(move || open_props(&ui, &st, &e.path, e.status, generation)));
    }
    {
        let (ui, st, e) = (ui.clone(), st.clone(), e.clone());
        add(
            "restore",
            changed,
            Box::new(move || {
                let paths = if e.is_dir {
                    match st.borrow().tree.as_ref() {
                        Some(t) => t.changed_under(&e.path, None),
                        None => return ui.toast(crate::i18n::tr("Wait for the comparison to load")),
                    }
                } else {
                    vec![e.path.clone()]
                };
                let scope = if e.is_dir {
                    crate::trf!("in {arg0}", arg0 = changes::display_marked(&e.path))
                } else {
                    crate::trf!("from {arg0}", arg0 = changes::display_marked(&e.path))
                };
                confirm_restore(&ui, &st, generation, paths, scope);
            }),
        );
    }
    {
        let (ui, st, e) = (ui.clone(), st.clone(), e.clone());
        add(
            "open",
            true,
            Box::new(move || {
                let s = st.borrow();
                // The snapshot's version (the old one); if it did not exist there, the new one
                let in_old = if s.separate {
                    s.cache.as_ref().and_then(|c| c.get(&e.path)).is_none_or(|[_, old]| old.is_some())
                } else {
                    // One that cannot be read is there, and it is not the new one
                    use std::io::ErrorKind::{NotADirectory, NotFound};
                    s.base_old.as_ref().is_some_and(|b| std::fs::symlink_metadata(changes::join(b, &e.path))
                        .err().is_none_or(|e| !matches!(e.kind(), NotFound | NotADirectory)))
                };
                let number = if in_old { s.a } else { s.b };
                if number != 0 {
                    let (cfg, shown, how) = (s.cfg.clone(), s.shown.clone(), if e.is_dir { Launch::Open } else { Launch::Containing });
                    drop(s);
                    return crate::window::launch_in_snapshot(&ui, &cfg, &shown, number, &e.path, how);
                }
                let Some(base) = s.base_new.clone() else {
                    return ui.toast(crate::i18n::tr("Cannot access the snapshot"));
                };
                drop(s);
                let file = gio::File::for_path(changes::join(&base, &e.path));
                let (ui, is_dir) = (ui.clone(), e.is_dir);
                glib::spawn_future_local(async move {
                    let launcher = gtk::FileLauncher::new(Some(&file));
                    let res = if is_dir {
                        launcher.launch_future(Some(&ui.window)).await
                    } else {
                        launcher.open_containing_folder_future(Some(&ui.window)).await
                    };
                    if let Err(err) = res {
                        ui.toast(&err.to_string());
                    }
                });
            }),
        );
    }
    {
        let (ui, e) = (ui.clone(), e.clone());
        add(
            "copy",
            true,
            Box::new(move || {
                ui.window.clipboard().set_text(&changes::display(&e.path));
                ui.toast(crate::i18n::tr("Path copied"));
            }),
        );
    }
    widget.insert_action_group("entry", Some(&group));

    let is_dir = e.is_dir;
    crate::window::attach_context_menu(widget, move || complete(entry_menu(is_dir, changed)));
}

fn entry_menu(is_dir: bool, changed: bool) -> gio::Menu {
    use crate::i18n::tr;
    let menu = gio::Menu::new();
    let s1 = gio::Menu::new();
    crate::menu::append(&s1, tr("Properties"), "entry.props", "document-properties-symbolic");
    if changed {
        let label = if is_dir { tr("Restore everything inside…") } else { tr("Restore…") };
        crate::menu::append(&s1, label, "entry.restore", "edit-undo-symbolic");
    }
    menu.append_section(None, &s1);
    let s2 = gio::Menu::new();
    crate::menu::append(&s2, tr("Explore in Files"), "entry.open", "folder-symbolic");
    crate::menu::append(&s2, tr("Copy path"), "entry.copy", "edit-copy-symbolic");
    menu.append_section(None, &s2);
    menu
}

/// How to open a path of a snapshot (see window::launch_in_snapshot).
#[derive(Clone, Copy)]
pub(crate) enum Launch {
    /// The file with its application, or the folder in Files.
    Open,
    /// The folder that contains it.
    Containing,
}

/// Whether the snapshots are separate filesystems (LVM), mounted only while they are read.
pub(crate) fn is_separate(ui: &Ui, cfg: &str) -> bool {
    ui.configs.borrow().iter().find(|c| c.name == cfg)
        .is_some_and(|c| c.is_lvm())
}

/// Checks that the snapshots `numbers` (0, the current system, needs nothing) are those `shown`, before
/// reading them. LVM: it also mounts them, as snapper does
/// for each of its own commands: not as a user request, so snapperd unmounts them
/// once nobody uses them. Returns the ones mounted, for [`release`]; if snapper
/// cannot mount one, its error (and nothing stays mounted), since reading the
/// empty mount point would show the versions as missing. Also if it cannot be seen from here.
pub(crate) async fn mount_for_read(proxy: &SnapperProxy<'static>, cfg: &str, shown: &snapper::Shown, numbers: &[u32]) -> zbus::Result<Vec<u32>> {
    if !shown.lvm {
        shown.only(numbers)?.check(proxy, cfg).await?;
        return Ok(Vec::new());
    }
    let mut mounted = Vec::new();
    for &n in numbers.iter().filter(|n| **n != 0) {
        if let Err(e) = snapper::mount(proxy, cfg, shown, n, false).await {
            release(proxy, cfg, mounted).await;
            return Err(e);
        }
        mounted.push(n);
    }
    Ok(mounted)
}

pub(crate) async fn release(proxy: &SnapperProxy<'static>, cfg: &str, mounted: Vec<u32>) {
    for n in mounted {
        if let Err(e) = proxy.umount_snapshot(cfg, n, false).await {
            glib::g_debug!("snapper-gtk", "UmountSnapshot {n}: {e}");
        }
    }
}

/// Runs `read` (in a thread) with the snapshots mounted only meanwhile. It fails if they are not those
/// `shown` anymore, also if they were replaced while reading.
pub(crate) async fn with_snapshots<T: Send + 'static>(
    proxy: &SnapperProxy<'static>,
    cfg: &str,
    shown: &snapper::Shown,
    numbers: &[u32],
    read: impl FnOnce() -> T + Send + 'static,
) -> zbus::Result<T> {
    let mounted = mount_for_read(proxy, cfg, shown, numbers).await?;
    let out = gio::spawn_blocking(read).await;
    release(proxy, cfg, mounted).await;
    shown.only(numbers)?.check(proxy, cfg).await?;
    out.map_err(|_| zbus::Error::Failure("the read failed".into()))
}

/// The two ways of going back to a whole snapshot.
#[derive(Clone, Copy)]
enum Way {
    Subvolume,
    Files,
}

/// Asks how to go back to snapshot `n`, the one `shown`. `undo`: file by file, the only way without Btrfs.
pub(crate) fn go_back(ui: &Rc<Ui>, cfg: &str, (n, shown): (u32, snapper::Shown), on_done: Option<Rc<dyn Fn()>>, undo: Rc<dyn Fn()>) {
    use crate::i18n::tr;
    let btrfs = ui.configs.borrow().iter().find(|c| c.name == cfg)
        .is_some_and(|c| c.is_btrfs());
    if !btrfs {
        return undo();
    }
    let body = format!("#{n} · {}", volume_label(ui, cfg));
    let dialog = adw::AlertDialog::new(Some(&tr("_Roll back to this snapshot").replace('_', "")), Some(&body));
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let is_root = ui.configs.borrow().iter().any(|c| c.name == cfg && c.subvolume == "/");
    let mut files = tr("Undoes each change right away, without restarting. What is there now is not kept.").to_string();
    if is_root {
        files.push(' ');
        files.push_str(tr("\n\nDoing this on “/” while the system is running can make it unstable.").trim());
    }
    let whole = tr("A copy of the snapshot takes its place, and what is there now is kept in a new snapshot. If it is in use, the change is seen after restarting.");
    for (way, title, subtitle) in [(Way::Subvolume, tr("Entire subvolume"), whole), (Way::Files, tr("File by file"), files.as_str())] {
        let row = adw::ActionRow::builder().title(title).subtitle(subtitle).use_markup(false).activatable(true).build();
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        let (weak, ui, cfg, shown, on_done, undo) = (dialog.downgrade(), ui.clone(), cfg.to_owned(), shown.clone(), on_done.clone(), undo.clone());
        row.connect_activated(move |_| {
            if let Some(dialog) = weak.upgrade() {
                dialog.close();
            }
            match way {
                Way::Files => undo(),
                Way::Subvolume => {
                    let (ui, cfg, shown, on_done, undo) = (ui.clone(), cfg.clone(), shown.clone(), on_done.clone(), undo.clone());
                    glib::spawn_future_local(async move { rollback_with_progress(&ui, &cfg, (n, shown), on_done, undo).await });
                }
            }
        });
        list.append(&row);
    }
    dialog.set_extra_child(Some(&list));
    dialog.add_response("cancel", tr("_Cancel"));
    dialog.set_close_response("cancel");
    dialog.present(Some(&ui.window));
}

/// Goes back to snapshot `n`, the one `shown`, as a whole, in the way this system allows (see `snapper::rollback_plan`).
/// `on_done`: if the change can already be seen. `undo`: what is offered if it is not possible.
async fn rollback_with_progress(ui: &Rc<Ui>, cfg: &str, (n, shown): (u32, snapper::Shown), on_done: Option<Rc<dyn Fn()>>, undo: Rc<dyn Fn()>) {
    use crate::i18n::tr;
    use snapper::RollbackPlan;
    let plan = match snapper::rollback_plan(cfg, n).await {
        Ok(plan) => plan,
        Err(e) => return ui.toast(crate::privileged::display_error(&e)),
    };
    // From here on the plan knows which one it is; before, only its number was known
    let Some(proxy) = ui.proxy() else { return };
    if let Err(e) = shown.check(&proxy, cfg).await {
        return ui.toast(&snapper::describe_error(&e));
    }
    let inform = |title: &str, body: &str| {
        let alert = adw::AlertDialog::new(Some(title), Some(body));
        alert.add_response("ok", tr("_OK"));
        alert.present(Some(&ui.window));
    };
    let refused = |why: &str| {
        let sub = ui.configs.borrow().iter().find(|c| c.name == cfg).map(|c| c.subvolume.clone());
        let title = crate::trf!("{path} cannot be rolled back", path = sub.as_deref().unwrap_or(cfg));
        let alert = adw::AlertDialog::new(Some(&title), Some(why));
        alert.add_responses(&[("cancel", tr("_Cancel")), ("undo", tr("File by file"))]);
        alert.set_default_response(Some("cancel"));
        alert.set_close_response("cancel");
        let undo = undo.clone();
        alert.connect_response(Some("undo"), move |_, _| undo());
        alert.present(Some(&ui.window));
    };
    let (body, path, token) = match plan {
        RollbackPlan::Refused(why) => return refused(&why),
        RollbackPlan::Snapper { token, notes } => {
            let mut body = vec![crate::trf!("The current system will be saved in a new snapshot. After restarting, the system will start from a writable copy of #{n}.", n = n)];
            body.extend(notes);
            (body.join("\n\n"), None, token)
        }
        RollbackPlan::Swap { path, token, notes } => {
            let mut body = vec![
                crate::trf!("The current contents of {path} will be saved in a new snapshot, and a writable copy of #{n} will take their place. The startup settings and fstab are not changed.", path = path, n = n),
                crate::trf!("If {path} is in use, the change takes effect after restarting. Restart soon: what is written there until then stays in the new snapshot.", path = path),
            ];
            body.extend(notes);
            (body.join("\n\n"), Some(path), token)
        }
    };
    let Some(mut options) = crate::window::rollback_options(ui, &body).await else { return };
    let Some(lock) = crate::window::lock_config(ui, cfg) else {
        return;
    };
    let op = ui.ops.start(&crate::trf!("Rolling back to #{n}", n = n));
    let Some(path) = path else {
        let res = snapper::rollback(cfg, n, &token, &options, |line| op.progress(0, 0, line)).await;
        drop(lock);
        return match res {
            Ok(_) => {
                op.done(tr("Done. Restart to boot from the snapshot."));
                inform(tr("Restart to finish"), &crate::trf!("Snapper has prepared startup from snapshot #{n}. The current system will not change until you restart.", n = n));
            }
            Err(e) => op.failed(&e),
        };
    };
    if !options.iter().any(|o| o == "--description") {
        options.extend(["--description".to_owned(), crate::trf!("Before rolling back to #{n}", n = n)]);
    }
    let res = snapper::swap(cfg, n, &token, &options).await;
    // The provisional subvolume may still be there
    let finished = |op: &crate::ops::Handle, left: &str, text: &str| if left.is_empty() { op.done(text) } else { op.warning(text, left) };
    drop(lock);
    match res {
        Ok((kept, true, left)) => {
            finished(&op, &left, &crate::trf!("{path} is now as it was in #{n}. The previous contents are in snapshot #{m}.", path = path, n = n, m = kept));
            if let Some(f) = on_done {
                f();
            }
        }
        Ok((kept, false, left)) => {
            finished(&op, &left, tr("Restart to finish"));
            inform(tr("Restart to finish"), &crate::trf!("{path} will be as it was in #{n} after restarting. What is written there until then stays in snapshot #{m}.", path = path, n = n, m = kept));
        }
        Err(e) => op.failed(&e),
    }
    crate::window::reload(ui);
}

/// “Configuration “root” (/)”, so it is clear which volume is affected.
pub(crate) fn volume_label(ui: &Rc<Ui>, cfg: &str) -> String {
    let sub = ui.configs.borrow().iter().find(|c| c.name == cfg).map(|c| c.subvolume.clone());
    match sub {
        Some(sub) => crate::trf!("configuration “{cfg}” ({arg0})", cfg = cfg, arg0 = sub),
        None => crate::trf!("configuration “{cfg}”", cfg = cfg),
    }
}

/// Restore the whole snapshot: undo all changes between a and b. Those that were shown: without
/// paths snapper would compare again and also delete what was created since then.
fn undo_all_dialog(ui: &Rc<Ui>, st: &Rc<RefCell<Browser>>) {
    let s = st.borrow();
    if let Err(msg) = s.can_restore(s.listed_for) {
        return ui.toast(msg);
    }
    let Some(tree) = s.tree() else { return };
    let counts = tree.node(0).counts;
    // The comparison the user is viewing when the dialog opens
    let (cfg, a, b, generation) = (s.cfg.clone(), s.a, s.b, s.listed_for);
    drop(s);

    if counts.total() == 0 {
        return ui.toast(crate::i18n::tr("No changes to undo"));
    }
    let Some(proxy) = ui.proxy() else { return };
    let (ui, st) = (ui.clone(), st.clone());
    glib::spawn_future_local(async move {
        // If snapperd does not answer, use the subvolume already loaded for the
        // sidebar; if that is unknown too, warn as if it were “/” (never omit it)
        let subvolume = proxy.get_config(&cfg).await.ok().map(|c| c.subvolume).or_else(|| {
            ui.configs.borrow().iter().find(|c| c.name == cfg).map(|c| c.subvolume.clone())
        });
        let is_root = subvolume.as_deref().is_none_or(|sub| sub == "/");

        let interval = if b == 0 {
            crate::trf!("from #{a} until now", a = a)
        } else {
            crate::trf!("between #{a} and #{b}", a = a, b = b)
        };
        let mut body = crate::trf!("Files on the current system in the {arg0} will be modified: changes made {interval} will be undone. {arg1} new items will be deleted, {arg2} modified items will return to their version in #{a}, and {arg3} deleted items will be recovered.", arg0 = volume_label(&ui, &cfg), interval = interval, arg1 = counts.created, arg2 = counts.modified, a = a, arg3 = counts.deleted);
        if b != 0 {
            body.push_str(&format!("\n\n{}", later_changes_note(a, b)));
        }
        body.push_str(&writable_note(&ui, &cfg, a, b).await);
        if is_root {
            body.push_str(crate::i18n::tr("\n\nDoing this on “/” while the system is running can make it unstable."));
        }
        let dialog = adw::AlertDialog::new(Some(&crate::i18n::tr("_Undo all changes").replace('_', "")), Some(&body));
        dialog.set_extra_child(Some(&crate::history::changes_box(tree.clone(), None).await));
        dialog.add_response("cancel", crate::i18n::tr("_Cancel"));
        dialog.add_response("undo", crate::i18n::tr("_Undo all changes"));
        dialog.set_response_appearance("undo", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");

        if dialog.choose_future(Some(&ui.window)).await.as_str() == "undo" {
            // If the comparison changed while the dialog was open, it is not applied
            if let Err(msg) = st.borrow().can_restore(generation) {
                return ui.toast(msg);
            }
            let on_restored = st.borrow().on_restored.clone();
            let paths = tree.changed_under("/", None);
            let removes = |p: &str| tree.find(p).and_then(|i| tree.node(i).status).is_some_and(|s| s & snapper::CREATED != 0);
            if restore_with_progress(&ui, &cfg, a, b, &tree.shown, &paths, removes).await.touched() && b == 0 {
                if let Some(f) = on_restored.and_then(|w| w.upgrade()) {
                    f();
                }
            }
        }
    });
}

/// Maximum number of search results.
const MAX_RESULTS: usize = 2000;

pub(crate) fn entry_widget(e: &changes::Entry) -> gtk::Box {
    let row = gtk::Box::builder()
        .spacing(12)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(6)
        .margin_end(6)
        .build();

    let icon = gtk::Image::from_icon_name(if e.is_dir {
        "folder-symbolic"
    } else if e.is_link {
        "insert-link-symbolic"
    } else {
        "text-x-generic-symbolic"
    });
    row.append(&icon);

    let labels = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .valign(gtk::Align::Center)
        .hexpand(true)
        .build();
    let name = gtk::Label::builder()
        .label(changes::display_marked(&e.name))
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::Middle)
        .build();
    labels.append(&name);

    let mut sub = Vec::new();
    if e.show_parent {
        let parent = e.path.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
        sub.push(if parent.is_empty() { "/".to_string() } else { changes::display(parent) });
    }
    if let Some(s) = e.status {
        if changes::Class::of(s) == changes::Class::Modified {
            let what = snapper::status_details(s).replacen(crate::i18n::tr("Modified"), "", 1);
            let what = what.trim_start_matches(" · ");
            if !what.is_empty() {
                sub.push(what.to_string());
            }
        }
        if !e.is_dir {
            let size = |v: Option<u64>| v.map(|n| glib::format_size(n).to_string());
            match (size(e.size_old), size(e.size_new)) {
                (Some(x), Some(y)) if x != y => sub.push(format!("{x} → {y}")),
                (Some(x), _) | (None, Some(x)) => sub.push(x),
                _ => {}
            }
        }
    }
    if e.is_dir && e.counts.total() > 0 {
        sub.push(e.counts.summary());
    }
    if !sub.is_empty() {
        labels.append(
            &gtk::Label::builder()
                .label(sub.join(" — "))
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .css_classes(["caption", "dim-label"])
                .build(),
        );
    }
    row.append(&labels);

    match e.status {
        Some(s) => {
            let class = changes::Class::of(s);
            row.append(
                &gtk::Label::builder()
                    .label(class.label())
                    .valign(gtk::Align::Center)
                    .css_classes(["caption-heading", class.css()])
                    .build(),
            );
        }
        None if e.counts.total() == 0 => {
            name.add_css_class("dim-label");
            icon.add_css_class("dim-label");
        }
        None => {}
    }
    if e.is_dir {
        row.append(&gtk::Image::from_icon_name("go-next-symbolic"));
    }
    row
}

fn comparison_date(timestamp: i64) -> String {
    glib::DateTime::from_unix_local(timestamp)
        .ok()
        .and_then(|date| date.format("%d/%m/%Y %H:%M").ok())
        .map(|date| date.to_string())
        .unwrap_or_default()
}

fn comparison_label(snapshot: &Snapshot) -> String {
    let name = if snapshot.description.trim().is_empty() {
        snapshot.kind_label().to_owned()
    } else {
        changes::display(&snapshot.description).replace(['\r', '\n'], " ")
    };
    format!("#{} {name}\n{}", snapshot.number, comparison_date(snapshot.date))
}

// Update only the label, without changing the selection or starting another comparison.
fn update_current_time(label: &gtk::Label) {
    let now = glib::real_time();
    label.set_text(&comparison_date(now / 1_000_000));
    let delay = 60_000_000 - now.rem_euclid(60_000_000);
    let weak = label.downgrade();
    glib::timeout_add_local_once(std::time::Duration::from_micros(delay as u64), move || {
        if let Some(label) = weak.upgrade() {
            update_current_time(&label);
        }
    });
}

/// Only the dropdown uses two lines.
fn comparison_factory(in_popup: bool) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_bind(move |_, obj| {
        let Some(item) = obj.downcast_ref::<gtk::ListItem>() else { return };
        let Some(value) = item.item().and_downcast::<gtk::StringObject>() else { return };
        let text = value.string();
        let (name, date) = text.split_once('\n').unwrap_or((&text, ""));
        let title = gtk::Label::builder()
            .label(name)
            .xalign(0.0)
            .single_line_mode(true)
            // In the menu, the name wraps to the available width without widening it.
            .hexpand(in_popup)
            .max_width_chars(if in_popup { 1 } else { 22 })
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        if !in_popup {
            title.set_width_chars(4);
            title.set_tooltip_text(Some(name));
            item.set_child(Some(&title));
            return;
        }
        let row = gtk::Box::new(gtk::Orientation::Vertical, 1);
        row.set_valign(gtk::Align::Center);
        row.set_margin_top(3);
        row.set_margin_bottom(3);
        row.append(&title);
        let timestamp = gtk::Label::builder()
            .label(date)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .xalign(0.0)
            .css_classes(["caption", "dim-label"])
            .build();
        if !text.contains('\n') {
            update_current_time(&timestamp);
        }
        row.append(&timestamp);
        item.set_child(Some(&row));
    });
    factory
}

#[path = "detail.rs"]
mod detail;
pub(crate) use detail::{push_detail, push_detail_at, ExplorerAction};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comparison_label_keeps_the_local_timestamp_on_its_own_line() {
        let mut snap = Snapshot {
            subvolume: "/".into(),
            number: 42, kind: 1, pre_number: 0, date: 1_700_000_000, user: 0,
            description: "Before\nupdating".into(), cleanup: String::new(),
            userdata: Default::default(),
        };
        let local = glib::DateTime::from_local(2026, 3, 5, 9, 7, 0.0).unwrap();
        snap.date = local.to_unix();
        let date = comparison_date(snap.date);
        assert_eq!(date, "05/03/2026 09:07");
        assert_eq!(comparison_label(&snap), format!("#42 Before updating\n{date}"));
        snap.description.clear();
        assert_eq!(comparison_label(&snap), format!("#42 Pre\n{date}"));
    }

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
