//! Dialogs of the main window: create, delete, shortcuts and About.
use super::*;


pub(super) fn create_dialog(ui: &Rc<Ui>) {
    create_dialog_from(ui, 0);
}

const SINGLE: u32 = 0;
const PRE: u32 = 1;
const POST: u32 = 2;
const COMMAND: u32 = 3;

/// The fields of a new snapshot, with what each one can be.
struct NewSnapshot {
    fields: gtk::ListBox,
    kind: adw::ComboRow,
    kinds: Rc<[u32]>,
    pre_row: adw::ComboRow,
    command: adw::EntryRow,
    source_row: adw::ComboRow,
    /// Number and label of what can be copied
    sources: Vec<(u32, String)>,
    desc: adw::EntryRow,
    cleanup: adw::ComboRow,
    important: adw::SwitchRow,
    userdata: adw::EntryRow,
    read_only: adw::SwitchRow,
}

fn kind_of(kinds: &[u32], row: &adw::ComboRow) -> u32 {
    kinds.get(row.selected() as usize).copied().unwrap_or(SINGLE)
}

/// `open_pres`: those without a post, so that a pair can be closed. Only Btrfs can copy another snapshot.
fn new_snapshot_fields(snaps: &[Snapshot], open_pres: &[Snapshot], source: u32, btrfs: bool) -> NewSnapshot {
    let (single, pre_label, post_label) = (
        crate::i18n::tr("Single"),
        crate::i18n::trc("snapshot type", "Pre"),
        crate::i18n::trc("snapshot type", "Post"),
    );
    let mut kinds = vec![(SINGLE, single), (PRE, pre_label)];
    if !open_pres.is_empty() {
        kinds.push((POST, post_label));
    }
    kinds.push((COMMAND, crate::i18n::tr("Command")));
    let kind_labels: Vec<&str> = kinds.iter().map(|k| k.1).collect();
    let kinds: Rc<[u32]> = kinds.iter().map(|k| k.0).collect();
    let kind = adw::ComboRow::builder()
        .title(crate::i18n::tr("Type"))
        .model(&gtk::StringList::new(&kind_labels))
        .build();
    let pre_labels: Vec<String> =
        open_pres.iter().rev().map(|p| format!("#{} {}", p.number, crate::changes::display(&p.description))).collect();
    let pre_labels: Vec<&str> = pre_labels.iter().map(String::as_str).collect();
    let pre_row = adw::ComboRow::builder()
        .title(crate::i18n::tr("Closes the pair started by"))
        .model(&gtk::StringList::new(&pre_labels))
        .visible(false)
        .build();
    let desc = adw::EntryRow::builder()
        .title(crate::i18n::tr("Description"))
        .activates_default(true)
        .build();
    let mut sources = vec![(0, crate::i18n::tr("Current system").to_owned())];
    sources.extend(snaps.iter().rev().filter(|s| s.number != 0)
        .map(|s| (s.number, format!("#{} {}", s.number, crate::changes::display(&s.description)))));
    let source_labels: Vec<&str> = sources.iter().map(|s| s.1.trim_end()).collect();
    let source_row = adw::ComboRow::builder()
        .title(crate::i18n::tr("Copy of"))
        .model(&gtk::StringList::new(&source_labels))
        .selected(sources.iter().position(|s| s.0 == source).unwrap_or(0) as u32)
        .visible(btrfs)
        .build();
    let command = adw::EntryRow::builder()
        .title(crate::i18n::tr("Command"))
        .tooltip_text(crate::i18n::tr("It runs as your user and without a terminal"))
        .activates_default(true)
        .visible(false)
        .build();
    let cleanup_labels: Vec<&str> = snapper::CLEANUP_ALGORITHMS.iter().map(|c| crate::i18n::tr(c.2)).collect();
    let cleanup = adw::ComboRow::builder()
        .title(crate::i18n::tr("Cleanup"))
        .model(&gtk::StringList::new(&cleanup_labels))
        .selected(snapper::CLEANUP_ALGORITHMS.iter().position(|c| c.0 == "number").unwrap_or(0) as u32)
        .build();
    let important = adw::SwitchRow::builder()
        .title(crate::i18n::tr("Important"))
        .subtitle(crate::i18n::tr("Counts towards “Maximum important”"))
        .build();
    let userdata = userdata_row("");
    let read_only = adw::SwitchRow::builder()
        .title(crate::i18n::tr("Read-only"))
        .subtitle(crate::i18n::tr("Disable to allow modifications later"))
        .active(true)
        .build();
    let fields = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    for w in [
        kind.upcast_ref::<gtk::Widget>(),
        pre_row.upcast_ref(),
        command.upcast_ref(),
        source_row.upcast_ref(),
        desc.upcast_ref(),
        cleanup.upcast_ref(),
        important.upcast_ref(),
        userdata.upcast_ref(),
        read_only.upcast_ref(),
    ] {
        fields.append(w);
    }
    {
        // Pre and post are always read-only in snapper
        let (pre_row, read_only, command, source_row) = (pre_row.clone(), read_only.clone(), command.clone(), source_row.clone());
        let kinds = kinds.clone();
        kind.connect_selected_notify(move |k| {
            let kind = kind_of(&kinds, k);
            pre_row.set_visible(kind == POST);
            command.set_visible(kind == COMMAND);
            source_row.set_visible(kind == SINGLE && btrfs);
            read_only.set_visible(kind == SINGLE);
        });
    }
    NewSnapshot { fields, kind, kinds, pre_row, command, source_row, sources, desc, cleanup, important, userdata, read_only }
}

/// It can only be created with valid user data and, before and after a command, with one.
fn check_new_snapshot(dialog: &adw::AlertDialog, new: &NewSnapshot) {
    let check = {
        let (d, userdata, command, kind) = (dialog.downgrade(), new.userdata.downgrade(), new.command.downgrade(), new.kind.downgrade());
        let kinds = new.kinds.clone();
        move || {
            let (Some(d), Some(userdata), Some(command), Some(kind)) =
                (d.upgrade(), userdata.upgrade(), command.upgrade(), kind.upgrade()) else { return };
            let ready = kind_of(&kinds, &kind) != COMMAND || !command.text().trim().is_empty();
            d.set_response_enabled("create", ready && snapper::parse_userdata(&userdata.text()).is_ok());
        }
    };
    let (on_command, on_kind) = (check.clone(), check.clone());
    new.userdata.connect_changed(move |_| check());
    new.command.connect_changed(move |_| on_command());
    new.kind.connect_selected_notify(move |_| on_kind());
}

async fn run_between(ui: &Ui, cfg: &str, command: &str, text: &str, algo: &str, ud: &HashMap<String, String>) {
    // Without the lock: it may take long, and it only creates snapshots
    let op = ui.ops.start(crate::i18n::tr("Before and after a command"));
    let res = snapper::create_around(cfg, command, text, algo, ud, |line| op.progress(0, 0, &String::from_utf8_lossy(line))).await;
    match res {
        Ok(w) if w.trim().is_empty() => op.done(command),
        // What the command wrote as errors: snapper does not say if it failed
        Ok(w) => op.warning(command, &w),
        Err(e) => op.failed(&e),
    }
}

/// `source`: the snapshot to copy (0 = the current system).
pub(super) fn create_dialog_from(ui: &Rc<Ui>, source: u32) {
    let (Some(proxy), Some(cfg)) = (ui.proxy(), ui.current_config()) else { return };
    let Some(subvolume) = ui.subvolume(&cfg) else { return };
    let ui = ui.clone();
    glib::spawn_future_local(async move {
        // Pre without post, so that a pair can be closed
        let snaps = snapper::list(&proxy, &cfg, &subvolume).await.unwrap_or_default();
        let closed: std::collections::HashSet<u32> = snaps.iter().filter(|s| s.kind == 2).map(|s| s.pre_number).collect();
        let open_pres: Vec<Snapshot> = snaps
            .iter()
            .filter(|s| s.kind == 1 && !closed.contains(&s.number))
            .cloned()
            .collect();

        let btrfs = ui.configs.borrow().iter().any(|c| c.name == cfg && c.is_btrfs());
        let new = new_snapshot_fields(&snaps, &open_pres, source, btrfs);

        let dialog = adw::AlertDialog::new(Some(crate::i18n::tr("New snapshot")), None);
        dialog.add_responses(&[("cancel", crate::i18n::tr("_Cancel")), ("create", crate::i18n::tr("_Create"))]);
        dialog.set_response_appearance("create", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("create"));
        dialog.set_close_response("cancel");
        dialog.set_extra_child(Some(&new.fields));
        check_new_snapshot(&dialog, &new);

        if dialog.choose_future(Some(&ui.window)).await != "create" {
            return;
        }
        let Ok(mut ud) = snapper::parse_userdata(&new.userdata.text()) else { return };
        let _working = working(&ui);
        if new.important.is_active() {
            ud.insert("important".into(), "yes".into());
        }
        let algo = snapper::CLEANUP_ALGORITHMS[new.cleanup.selected() as usize].0;
        let chosen = kind_of(&new.kinds, &new.kind);
        if chosen == COMMAND {
            if let Err(e) = snapper::check_config(&proxy, &cfg, &subvolume).await {
                return ui.toast(&e);
            }
            let text = new.desc.text();
            run_between(&ui, &cfg, new.command.text().trim(), &text, algo, &ud).await;
            return reload(&ui);
        }
        let ud = snapper::to_wire(&ud);
        let ud = snapper::borrowed(&ud);
        let text = crate::changes::escape(new.desc.text().as_bytes());
        let source = if btrfs { new.sources.get(new.source_row.selected() as usize).map_or(0, |s| s.0) } else { 0 };
        let pre = open_pres.iter().rev().nth(new.pre_row.selected() as usize).filter(|_| chosen == POST);
        // The configuration and the snapshot that is used have to be those that were shown
        let (proxy, _held) = match snapper::hold(&cfg).await {
            Ok(held) => held,
            Err(e) => return ui.toast(&e),
        };
        if let Err(e) = snapper::check_config(&proxy, &cfg, &subvolume).await {
            return ui.toast(&e);
        }
        if let Some(used) = pre.or(snaps.iter().find(|s| chosen == SINGLE && s.number == source && source != 0)) {
            if let Err(e) = snapper::still_there(&proxy, &cfg, used).await {
                return ui.toast(&snapper::describe_error(&e));
            }
        }
        let res = match chosen {
            PRE => proxy.create_pre_snapshot(&cfg, &text, algo, ud).await,
            POST => {
                let Some(pre) = pre else { return };
                proxy.create_post_snapshot(&cfg, pre.number, &text, algo, ud).await
            }
            // The usual call, which old versions of snapperd also have
            _ if source == 0 && new.read_only.is_active() => proxy.create_single_snapshot(&cfg, &text, algo, ud).await,
            _ => proxy.create_single_snapshot_v2(&cfg, source, new.read_only.is_active(), &text, algo, ud).await,
        };
        match res {
            Ok(n) => {
                ui.toast(&crate::trf!("Snapshot #{n} created", n = n));
                reload(&ui);
            }
            Err(e) if snapper::is_unknown_method(&e) && source == 0 => {
                ui.toast(crate::i18n::tr("This version of snapper does not support creating writable snapshots"))
            }
            Err(e) => ui.toast(&snapper::describe_error(&e)),
        }
    });
}

pub(crate) fn confirm_delete(ui: &Rc<Ui>, cfg: &str, pre: &Snapshot, post: &Option<Snapshot>) {
    let shown: Vec<Snapshot> = std::iter::once(pre.clone()).chain(post.clone()).collect();
    let label = numbers_label(pre, post);

    let dialog = adw::AlertDialog::new(
        Some(crate::i18n::tr("Delete snapshot?")),
        Some(&crate::trf!("{label} will be permanently deleted.", label = label)),
    );
    dialog.add_responses(&[("cancel", crate::i18n::tr("_Cancel")), ("delete", crate::i18n::tr("_Delete"))]);
    dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let wait = wait_check(ui, cfg, &dialog);

    let (ui, cfg) = (ui.clone(), cfg.to_string());
    glib::spawn_future_local(async move {
        if dialog.choose_future(Some(&ui.window)).await != "delete" {
            return;
        }
        match delete_and_verify(&ui, &cfg, &shown).await {
            Ok(msg) => {
                ui.toast(&msg);
                wait_for_space(&ui, &cfg, &wait);
                ui.close_detail_of(&cfg, &shown.iter().collect::<Vec<_>>());
                reload(&ui);
            }
            Err(e) => {
                ui.toast(&e);
                reload(&ui);
            }
        }
    });
}

/// Btrfs frees the space some time after deleting: whether to say when it is done.
pub(super) fn wait_check(ui: &Rc<Ui>, cfg: &str, dialog: &adw::AlertDialog) -> gtk::CheckButton {
    let check = gtk::CheckButton::builder()
        .label(crate::i18n::tr("Tell me when the space is free"))
        .halign(gtk::Align::Center)
        .build();
    let btrfs = ui.configs.borrow().iter().any(|c| c.name == cfg && c.is_btrfs());
    if btrfs {
        dialog.set_extra_child(Some(&check));
    }
    check
}

/// `snapper delete --sync`, without holding up the window.
pub(super) fn wait_for_space(ui: &Rc<Ui>, cfg: &str, check: &gtk::CheckButton) {
    let Some(proxy) = ui.proxy().filter(|_| check.is_active()) else { return };
    let (op, cfg) = (ui.ops.start(crate::i18n::tr("Free up space")), cfg.to_owned());
    glib::spawn_future_local(async move {
        op.progress(0, 0, "Btrfs");
        match proxy.sync(&cfg).await {
            Ok(()) => op.done(crate::i18n::tr("Cleanup completed")),
            Err(e) => op.failed(&snapper::describe_error(&e)),
        }
    });
}

/// `snapper modify --default`: the system will start from the snapshot `shown`.
pub(super) fn confirm_default(ui: &Rc<Ui>, cfg: &str, shown: &Snapshot) {
    use crate::i18n::tr;
    let Some(proxy) = ui.proxy() else { return };
    let (ui, cfg, shown) = (ui.clone(), cfg.to_owned(), shown.clone());
    glib::spawn_future_local(async move {
        let number = shown.number;
        let mut body = crate::trf!("After restarting, the system will start from snapshot #{n}, and what you change will be saved in it.", n = number);
        let read_only = snapper::is_read_only(&proxy, &cfg, &shown).await;
        if let Some(e) = read_only.as_ref().err().filter(|e| snapper::is_changed(e)) {
            ui.toast(&snapper::describe_error(e));
            return reload(&ui);
        }
        if read_only.unwrap_or(true) {
            body.push_str("\n\n");
            body.push_str(tr("This snapshot is read-only: the system may not start properly from it."));
        }
        body.push_str(&fixed_subvolume_note());
        let dialog = adw::AlertDialog::new(Some(tr("Set as default")), Some(&body));
        dialog.add_responses(&[("cancel", tr("_Cancel")), ("default", tr("Set as default"))]);
        dialog.set_response_appearance("default", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        if dialog.choose_future(Some(&ui.window)).await != "default" {
            return;
        }
        let Some(_lock) = lock_config(&ui, &cfg) else { return };
        let (proxy, _held) = match snapper::hold(&cfg).await {
            Ok(held) => held,
            Err(e) => return ui.toast(&e),
        };
        if let Err(e) = snapper::still_there(&proxy, &cfg, &shown).await {
            ui.toast(&snapper::describe_error(&e));
            return reload(&ui);
        }
        match snapper::set_default(&cfg, &shown).await {
            Ok(()) => ui.toast(tr("Restart to finish")),
            Err(e) => ui.toast(crate::privileged::display_error(&e)),
        }
        reload(&ui);
    });
}

/// Warns if the startup ignores the default snapshot.
pub(crate) fn fixed_subvolume_note() -> String {
    if !snapper::fixed_subvolume() {
        return String::new();
    }
    format!("\n\n{}", crate::i18n::tr("This computer always starts from the same subvolume (rootflags=subvol=…), so this may have no effect."))
}

/// What `rollback` puts on the snapshots it creates. `None`: cancelled.
pub(crate) async fn rollback_options(ui: &Rc<Ui>, body: &str) -> Option<Vec<String>> {
    use crate::i18n::tr;
    let fields = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let description = adw::EntryRow::builder().title(tr("Description")).build();
    let mut labels = vec![tr("Default")];
    // The pairs do not apply here
    let algorithms: Vec<_> = snapper::CLEANUP_ALGORITHMS.iter().filter(|c| c.0 != "empty-pre-post").collect();
    labels.extend(algorithms.iter().map(|c| tr(c.2)));
    let cleanup = adw::ComboRow::builder().title(tr("Cleanup")).model(&gtk::StringList::new(&labels)).build();
    let userdata = userdata_row("");
    fields.append(&description);
    fields.append(&cleanup);
    fields.append(&userdata);
    let dialog = adw::AlertDialog::new(Some(&tr("_Roll back to this snapshot").replace('_', "")), Some(body));
    dialog.set_extra_child(Some(&fields));
    dialog.add_responses(&[("cancel", tr("_Cancel")), ("rollback", tr("_Roll back to this snapshot"))]);
    dialog.set_response_appearance("rollback", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    {
        let d = dialog.downgrade();
        userdata.connect_changed(move |r| {
            if let Some(d) = d.upgrade() { d.set_response_enabled("rollback", snapper::parse_userdata(&r.text()).is_ok()) }
        });
    }
    if dialog.choose_future(Some(&ui.window)).await != "rollback" {
        return None;
    }
    let mut options = Vec::new();
    let text = description.text();
    if !text.trim().is_empty() {
        options.extend(["--description".to_owned(), text.trim().to_owned()]);
    }
    if let Some(algorithm) = (cleanup.selected() as usize).checked_sub(1).and_then(|i| algorithms.get(i)) {
        options.extend(["--cleanup-algorithm".to_owned(), algorithm.0.to_owned()]);
    }
    let pairs = snapper::parse_userdata(&userdata.text()).ok()?;
    if !pairs.is_empty() {
        options.extend(["--userdata".to_owned(), snapper::format_userdata(&pairs)?.replace(", ", ",")]);
    }
    Some(options)
}

/// Deletes and checks what was really deleted: snapper may refuse to delete some (the one in use as the
/// system, for example) without an error, or fail when it has already deleted others. Only if all of
/// them are still as they were `shown`. An error: nothing is known to be deleted.
pub(super) async fn delete_and_verify(ui: &Rc<Ui>, cfg: &str, shown: &[Snapshot]) -> Result<String, String> {
    let Some(_lock) = lock_config(ui, cfg) else {
        return Err(crate::i18n::tr("Operation cancelled").into());
    };
    delete_shown(cfg, shown).await
}

/// The same without a window that could be doing something else with them.
pub(super) async fn delete_shown(cfg: &str, shown: &[Snapshot]) -> Result<String, String> {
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

// ── Window actions ──────────────────────────────────────────────

pub(super) fn protected_dialog(ui: &Rc<Ui>, open: fn(&Rc<Ui>)) {
    let ui = ui.clone();
    let cfg = ui.current_config();
    glib::spawn_future_local(async move {
        match crate::admin::authorize().await {
            Ok(()) if ui.window.is_visible() && ui.current_config() == cfg => open(&ui),
            Ok(()) => (),
            Err(e) => ui.toast(crate::privileged::display_error(&e)),
        }
    });
}
pub(super) fn shortcuts_dialog(ui: &Rc<Ui>) {
    use crate::i18n::tr;
    let dialog = adw::PreferencesDialog::builder()
        .title(tr("Keyboard shortcuts"))
        .search_enabled(false)
        .build();
    let page = adw::PreferencesPage::new();
    let add_group = |title: &str, shortcuts: &[(&str, &str)]| {
        let group = adw::PreferencesGroup::builder().title(title).build();
        for &(name, keys) in shortcuts {
            let row = adw::ActionRow::builder().title(name).use_markup(false).build();
            let keys = gtk::ShortcutLabel::new(keys);
            keys.set_valign(gtk::Align::Center);
            row.add_suffix(&keys);
            group.add(&row);
        }
        page.add(&group);
    };
    add_group(tr("Snapshots"), &[
        (tr("New snapshot"), "<Control>n"),
        (tr("Refresh"), "F5 <Control>r"),
        (tr("Search"), "<Control>f"),
        (tr("Properties"), "<Alt>Return"),
        (tr("Delete"), "Delete"),
        (tr("Select all"), "<Control>a"),
        (tr("Deselect all"), "<Control><Shift>a"),
        (tr("Configuration settings"), "<Control>comma"),
    ]);
    add_group(tr("File explorer"), &[
        (tr("Search"), "<Control>f"),
        (tr("Path"), "<Control>l"),
        (tr("Parent folder"), "<Alt>Up"),
        (tr("Properties"), "<Alt>Return"),
        (tr("Copy path"), "<Control>c"),
        (tr("Select all"), "<Control>a"),
        (tr("Deselect all"), "<Control><Shift>a"),
        (tr("More Options"), "<Alt>m"),
    ]);
    add_group(tr("General"), &[
        (tr("Main menu"), "F10"),
        (tr("Context menu"), "Menu <Shift>F10"),
        (tr("Keyboard shortcuts"), "<Control>question"),
        (tr("Close"), "<Control>w <Control>q"),
    ]);
    dialog.add(&page);
    dialog.present(Some(&ui.window));
}

pub(super) fn about(ui: &Rc<Ui>) {
    use crate::i18n::tr;
    const REPOSITORY: &str = "https://github.com/jsunyermias/Checkpoints";
    let comments = [
        tr("Graphical interface for Snapper"),
        tr("Browse, create and delete snapshots, compare them with each other or with the current system, and restore single files or a whole snapshot."),
        tr("It also manages the settings of each subvolume and the routines that create and clean up snapshots automatically."),
    ]
    .map(|text| glib::markup_escape_text(text).to_string())
    .join("\n\n");
    let dialog = adw::AboutDialog::builder()
        .application_name(crate::app_name())
        .application_icon(crate::APP_ID)
        .version(env!("CARGO_PKG_VERSION"))
        .developer_name("jsunyermias")
        .comments(comments)
        .issue_url(format!("{REPOSITORY}/issues"))
        .license_type(gtk::License::Gpl30)
        .build();
    dialog.add_link("GitHub", REPOSITORY);
    // snapper.io does not answer over HTTPS
    dialog.add_link(&crate::trf!("{name} documentation", name = "Snapper"), "http://snapper.io/documentation.html");
    dialog.add_link(&crate::trf!("{name} documentation", name = "Btrfs"), "https://btrfs.readthedocs.io/");
    // The manual page of the project, which leads to those of each command
    dialog.add_link(&crate::trf!("{name} documentation", name = "LVM"), "https://man7.org/linux/man-pages/man8/lvm.8.html");
    dialog.add_link("Checkpoints Extension", &format!("{REPOSITORY}#checkpoints-extension"));
    // AdwAboutDialog has no place for this: under the first rows of its main page. If another
    // version is built differently, the link above remains.
    if let Some(rows) = dialog.child().and_then(|child| first_group(&child)) {
        if let Some(page) = rows.parent().and_downcast::<gtk::Box>() {
            let group = adw::PreferencesGroup::new();
            group.add(&crate::companion::row());
            page.insert_child_after(&group, Some(&rows));
        }
    }
    dialog.present(Some(&ui.window));
}

fn first_group(widget: &gtk::Widget) -> Option<gtk::Widget> {
    if widget.is::<adw::PreferencesGroup>() {
        return Some(widget.clone());
    }
    std::iter::successors(widget.first_child(), |child| child.next_sibling()).find_map(|child| first_group(&child))
}
