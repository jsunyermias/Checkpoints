//! Restoring items, undoing all the changes and going back to a snapshot, with their questions.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::changes;
use crate::comparison::{later_changes_note, Browser};
use crate::mounting::{mount_for_read, release};
use crate::snapper;
use crate::window::Ui;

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

pub(crate) async fn restore_locked(ui: &Rc<Ui>, cfg: &str, a: u32, b: u32, shown: &snapper::Shown, items: &[snapper::UndoItem]) -> Restored {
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

/// Warning for the restore dialogs if those compared (`shown`) are writable: their
/// contents may have changed after the comparison was calculated. Empty otherwise.
pub(crate) async fn writable_note(ui: &Rc<Ui>, cfg: &str, shown: &snapper::Shown) -> String {
    let Some(proxy) = ui.proxy() else { return String::new() };
    let mut writable = Vec::new();
    for snapshot in &shown.snapshots {
        // If snapperd cannot answer, no warning is shown; if it is another one now, nothing will be restored
        if snapper::is_read_only(&proxy, cfg, snapshot).await == Ok(false) {
            writable.push(format!("#{}", snapshot.number));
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
            Some(&crate::trf!("Files on the current system in the {arg0} will be modified. Items {scope} {to}.{arg1}", arg0 = volume_label(&ui, &cfg), scope = scope, to = to, arg1 = writable_note(&ui, &cfg, &tree.shown).await)),
        );
        dialog.set_extra_child(Some(&crate::widgets::changes_box(tree.clone(), Some(paths.clone())).await));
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

/// Whether the snapshots are separate filesystems (LVM), mounted only while they are read.
pub(crate) fn is_separate(ui: &Ui, cfg: &str) -> bool {
    ui.configs.borrow().iter().find(|c| c.name == cfg)
        .is_some_and(|c| c.is_lvm())
}

/// The two ways of going back to a whole snapshot.
#[derive(Clone, Copy)]
pub(crate) enum Way {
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
pub(crate) async fn rollback_with_progress(ui: &Rc<Ui>, cfg: &str, (n, shown): (u32, snapper::Shown), on_done: Option<Rc<dyn Fn()>>, undo: Rc<dyn Fn()>) {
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
pub(crate) fn undo_all_dialog(ui: &Rc<Ui>, st: &Rc<RefCell<Browser>>) {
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
    let (ui, st) = (ui.clone(), st.clone());
    glib::spawn_future_local(async move {
        let is_root = tree.shown.subvolume == "/";

        let interval = if b == 0 {
            crate::trf!("from #{a} until now", a = a)
        } else {
            crate::trf!("between #{a} and #{b}", a = a, b = b)
        };
        let mut body = crate::trf!("Files on the current system in the {arg0} will be modified: changes made {interval} will be undone. {arg1} new items will be deleted, {arg2} modified items will return to their version in #{a}, and {arg3} deleted items will be recovered.", arg0 = volume_label(&ui, &cfg), interval = interval, arg1 = counts.created, arg2 = counts.modified, a = a, arg3 = counts.deleted);
        if b != 0 {
            body.push_str(&format!("\n\n{}", later_changes_note(a, b)));
        }
        body.push_str(&writable_note(&ui, &cfg, &tree.shown).await);
        if is_root {
            body.push_str(crate::i18n::tr("\n\nDoing this on “/” while the system is running can make it unstable."));
        }
        let dialog = adw::AlertDialog::new(Some(&crate::i18n::tr("_Undo all changes").replace('_', "")), Some(&body));
        dialog.set_extra_child(Some(&crate::widgets::changes_box(tree.clone(), None).await));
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
