//! The snapshot list: grouping, mounted snapshots, used space, selection and menus.
use super::*;

/// Groups pre/post into a single entry, as `snapper list` does.
pub(super) fn group(snaps: Vec<Snapshot>) -> Vec<(Snapshot, Option<Snapshot>)> {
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

pub(crate) fn fmt_date(ts: i64) -> String {
    glib::DateTime::from_unix_local(ts)
        .ok()
        .and_then(|d| d.format("%e %b %Y, %H:%M").ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

pub(crate) fn fmt_user(uid: u32) -> String {
    if uid == 0 { "root".into() } else { format!("uid {uid}") }
}

pub(crate) fn numbers_label(pre: &Snapshot, post: &Option<Snapshot>) -> String {
    match post {
        Some(p) => format!("#{} → #{}", pre.number, p.number),
        None => format!("#{}", pre.number),
    }
}

pub(crate) fn title_of(pre: &Snapshot, post: &Option<Snapshot>) -> String {
    let d = if pre.description.is_empty() {
        post.as_ref().map(|p| p.description.as_str()).unwrap_or("")
    } else {
        pre.description.as_str()
    };
    if d.is_empty() { crate::i18n::tr("No description").into() } else { crate::changes::display(d) }
}

/// System mount points (from /proc/self/mountinfo, with the kernel's
/// octal escapes undone).
pub(super) fn system_mount_points() -> std::collections::HashSet<std::path::PathBuf> {
    std::fs::read("/proc/self/mountinfo").map(|t| parse_mount_points(&t)).unwrap_or_default()
}

pub(super) fn parse_mount_points(text: &[u8]) -> std::collections::HashSet<std::path::PathBuf> {
    text.split(|b| *b == b'\n')
        .filter_map(|line| line.split(|b| *b == b' ').nth(4))
        .map(snapper::mount_field)
        .collect()
}

/// Snapshots mounted as a separate filesystem (LVM, for example).
/// On Btrfs they do not need to be mounted, so they never show up here.
pub(super) fn mounted_snapshots(subvolume: &str) -> std::collections::HashSet<u32> {
    snapshots_in(subvolume, &system_mount_points())
}

pub(super) fn snapshots_in(subvolume: &str, mounts: &std::collections::HashSet<std::path::PathBuf>) -> std::collections::HashSet<u32> {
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

/// Selected items that no longer exist leave the selection
/// and the rest are updated with the new data (it may have changed elsewhere)
fn keep_selected(ui: &Ui, entries: &[(Snapshot, Option<Snapshot>)]) {
    let fresh: HashMap<u32, (Snapshot, Option<Snapshot>)> =
        entries.iter().map(|(p, q)| (p.number, (p.clone(), q.clone()))).collect();
    let mut sel = ui.selected.borrow_mut();
    sel.retain(|n, _| fresh.contains_key(n));
    for (n, v) in sel.iter_mut() {
        *v = fresh[n].clone();
    }
}

fn connect_row_menu(ui: &Rc<Ui>, row: &adw::ActionRow, pre: &Snapshot, post: Option<&Snapshot>, btrfs: bool) {
    let (weak, number, pair) = (Rc::downgrade(ui), pre.number, post.is_some() || pre.cleanup == "empty-pre-post");
    let single = post.is_none();
    attach_context_menu(row, move || {
        let Some(ui) = weak.upgrade() else { return gio::Menu::new() };
        let selected = ui.selected.borrow();
        // On one of several selected snapshots, the menu is for all of them
        if selected.len() > 1 && selected.contains_key(&number) {
            let pairs = selected.values().any(|(_, post)| post.is_some());
            snapshot_context_menu(selected.len(), count(&selected), pairs)
        } else {
            let menu = snapshot_context_menu(selected.len(), 0, pair);
            // Only if the system starts from the default snapshot, and it is another one
            let default = single && ui.boot.get().default.is_some_and(|d| d != number);
            menu.insert_section(1, None, &whole_items(btrfs, default));
            menu
        }
    });
}

/// Selection circle, always on the left of the row.
fn row_circle(ui: &Rc<Ui>, cfg: &str, pre: &Snapshot, post: &Option<Snapshot>) -> gtk::CheckButton {
    let check = crate::selection::circle(&crate::trf!("Select {arg0} {arg1}", arg0 = numbers_label(pre, post), arg1 = title_of(pre, post)));
    check.set_tooltip_text(Some(crate::i18n::tr("Select")));
    check.set_active(ui.selected.borrow().contains_key(&pre.number));
    {
        let (ui, pre, post) = (ui.clone(), pre.clone(), post.clone());
        let cfg = cfg.to_string();
        check.connect_toggled(move |c| {
            if c.is_active() {
                ui.selected_cfg.replace(Some(cfg.clone()));
                ui.selected.borrow_mut().insert(pre.number, (pre.clone(), post.clone()));
            } else {
                ui.selected.borrow_mut().remove(&pre.number);
            }
            update_selection(&ui);
        });
    }
    check
}

pub(super) async fn fill_snapshots(ui: &Rc<Ui>, cfg: &str, snaps: Vec<Snapshot>, generation: u64) {
    ui.snap_list.remove_all();
    ui.list_rows.borrow_mut().clear();
    let started = std::time::Instant::now();
    ui.listed_snapshots.replace(Some((cfg.to_owned(), snaps.clone())));
    ui.boot.set(snapper::Boot::default());
    let entries = group(snaps);
    keep_selected(ui, &entries);
    update_selection(ui);

    if entries.is_empty() {
        ui.show_status(
            "document-open-recent-symbolic",
            crate::i18n::tr("No snapshots"),
            crate::i18n::tr("Press + to create the first one."),
        );
        ui.first_btn.set_visible(true);
        return;
    }

    let subvolume = ui.configs.borrow().iter().find(|c| c.name == cfg).map(|c| c.subvolume.clone());
    let mounted = subvolume.map(|s| mounted_snapshots(&s)).unwrap_or_default();
    let config = ui.configs.borrow().iter().find(|c| c.name == cfg).cloned();
    let btrfs = config.as_ref().is_some_and(|c| c.is_btrfs());
    let mut marks = Vec::new();
    // Rows to add the used space to, as `snapper list` does with quotas
    let mut used_rows = Vec::new();

    let mut batch = std::time::Instant::now();
    for (index, (pre, post)) in entries.into_iter().enumerate() {
        if index > 0 && (index == 12 || batch.elapsed().as_millis() >= 8) {
            glib::timeout_future(std::time::Duration::from_millis(1)).await;
            if ui.generation.get() != generation {
                return;
            }
            batch = std::time::Instant::now();
        }
        let kind = if post.is_some() { snapper::pair_label() } else { pre.kind_label() };
        let subtitle = format!(
            "{} · {} · {}",
            numbers_label(&pre, &post),
            fmt_date(pre.date),
            kind
        );
        let row = adw::ActionRow::builder()
            .title(title_of(&pre, &post))
            .subtitle(&subtitle)
            .use_markup(false)
            .activatable(true)
            .build();
        used_rows.push((std::iter::once(pre.number).chain(post.iter().map(|p| p.number)).collect::<Vec<_>>(), row.clone(), subtitle));

        // No delete button on the row (too easy to click by mistake):
        // delete stays in the context menu and in the ⋮ menu of the details.
        let mounted_here: Vec<u32> =
            std::iter::once(pre.number).chain(post.iter().map(|p| p.number)).filter(|n| mounted.contains(n)).collect();
        row.insert_action_group("sel", Some(&ui.selection_group));
        row.insert_action_group("snap", Some(&snapshot_actions(ui, cfg, &pre, &post, &mounted_here)));
        // Active or default, known later
        let mark = gtk::Label::builder()
            .valign(gtk::Align::Center)
            .css_classes(["caption-heading", "boot-mark"])
            .visible(false)
            .build();
        row.add_suffix(&mark);
        marks.push((std::iter::once(pre.number).chain(post.iter().map(|p| p.number)).collect::<Vec<_>>(), mark));
        // Cleanup selector, then unmount (if mounted), then the arrow
        row.add_suffix(&cleanup_button(&pre, &post, ui));
        if !mounted_here.is_empty() {
            row.add_suffix(&gtk::Button::builder()
                .icon_name("media-eject-symbolic")
                .tooltip_text(crate::i18n::tr("Unmount"))
                .action_name("snap.umount")
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build());
        }
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        connect_row_menu(ui, &row, &pre, post.as_ref(), btrfs);

        let check = row_circle(ui, cfg, &pre, &post);
        row.add_prefix(&check);
        let list_row = ListRow { number: pre.number, post: post.as_ref().map(|p| p.number), check, row: row.clone() };
        list_row.mark(ui.open_snapshot.get());
        ui.list_rows.borrow_mut().push(list_row);

        {
            let (ui, cfg) = (ui.clone(), cfg.to_string());
            row.connect_activated(move |_| push_detail(&ui, &cfg, &pre, &post));
        }

        ui.snap_list.append(&row);
        if index == 0 {
            ui.stack.set_visible_child_name("list");
            glib::g_debug!("snapper-gtk", "First row: {:?}", started.elapsed());
        }
    }
    glib::g_debug!("snapper-gtk", "Full list: {:?}", started.elapsed());
    ui.stack.set_visible_child_name("list");
    update_not_found(ui);
    if let (Some(config), Some(proxy)) = (config, ui.proxy()) {
        let boot = snapper::boot(&proxy, &config).await;
        if ui.generation.get() != generation {
            return;
        }
        ui.boot.set(boot);
        for (numbers, mark) in marks {
            if let Some((text, tooltip)) = boot_mark(boot, &numbers) {
                mark.set_label(&text);
                mark.set_tooltip_text(Some(&tooltip));
                mark.set_visible(true);
            }
        }
    }
    show_used_space(ui, cfg, used_rows, generation).await;
}

/// Text and explanation for the row of these snapshots, if the system starts from one.
fn boot_mark(boot: snapper::Boot, numbers: &[u32]) -> Option<(String, String)> {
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
pub(super) fn has_quota(config: &snapper::Config) -> bool {
    config.is_btrfs()
        && config.attrs.get("QGROUP").is_some_and(|q| !q.trim().is_empty())
}

/// Adds to each row the space only its snapshots take (both for a pre/post pair).
pub(super) async fn show_used_space(ui: &Rc<Ui>, cfg: &str, rows: Vec<(Vec<u32>, adw::ActionRow, String)>, generation: u64) {
    let quota = ui.configs.borrow().iter().find(|c| c.name == cfg).is_some_and(has_quota);
    let Some(proxy) = ui.proxy().filter(|_| quota) else { return };
    if let Err(e) = proxy.calculate_used_space(cfg).await {
        return glib::g_debug!("snapper-gtk", "CalculateUsedSpace: {e}");
    }
    for (numbers, row, subtitle) in rows {
        let mut used = 0u64;
        for n in numbers {
            match proxy.get_used_space(cfg, n).await {
                Ok(bytes) => used += bytes,
                Err(e) => return glib::g_debug!("snapper-gtk", "GetUsedSpace {n}: {e}"),
            }
        }
        if ui.generation.get() != generation {
            return;
        }
        row.set_subtitle(&format!("{subtitle} · {}", crate::trf!("{size} used", size = glib::format_size(used))));
    }
}

/// Of a pair, both.
fn count(selected: &std::collections::BTreeMap<u32, (Snapshot, Option<Snapshot>)>) -> usize {
    selected.values().map(|(_, post)| 1 + usize::from(post.is_some())).sum()
}

pub(super) fn update_selection(ui: &Rc<Ui>) {
    let n = count(&ui.selected.borrow());
    ui.sel_count.set_visible(n > 0);
    if n > 0 {
        ui.sel_count.set_text(&crate::trnf!("{n} snapshot selected", "{n} snapshots selected", n, n = n));
    }
}

/// With the sidebar and the content side by side, clicking the open
/// configuration does nothing, so it does not react to the pointer. When collapsed
/// it opens the content again, so it keeps its feedback.
pub(super) fn mark_current(ui: &Rc<Ui>) {
    let selected = ui.config_list.selected_row();
    let mut row = ui.config_list.first_child();
    while let Some(r) = row {
        let current = !ui.split.is_collapsed() && selected.as_ref().is_some_and(|s| s.upcast_ref::<gtk::Widget>() == &r);
        if current { r.add_css_class("current") } else { r.remove_css_class("current") }
        row = r.next_sibling();
    }
}

pub(super) fn place_ops_indicator(ui: &Rc<Ui>) {
    let w = ui.ops.widget();
    let (from, to) = if ui.split.is_collapsed() {
        (&ui.sidebar_overlay, &ui.window_overlay)
    } else {
        (&ui.window_overlay, &ui.sidebar_overlay)
    };
    // Over the whole window it leaves the left corner to the selection counters
    w.set_halign(if ui.split.is_collapsed() { gtk::Align::End } else { gtk::Align::Fill });
    if w.parent().as_ref() == Some(from.upcast_ref()) {
        from.remove_overlay(w);
        to.add_overlay(w);
    }
}

pub(super) fn clear_selection(ui: &Rc<Ui>) {
    ui.selected.borrow_mut().clear();
    ui.selected_cfg.replace(None);
    for r in ui.list_rows.borrow().iter() {
        r.check.set_active(false);
    }
    update_selection(ui);
}

/// The same once something has been done with `done`, unless others have been selected meanwhile.
fn clear_done(ui: &Rc<Ui>, cfg: &str, done: &[(Snapshot, Option<Snapshot>)]) {
    let same = {
        let now = ui.selected.borrow();
        ui.selected_cfg.borrow().as_deref() == Some(cfg)
            && now.len() == done.len()
            && done.iter().all(|(pre, _)| now.get(&pre.number).is_some_and(|(now, _)| now.is_same(pre)))
    };
    if same {
        clear_selection(ui);
    }
}

/// Whether the description of a snapshot has the text that is being searched.
fn found(query: &str, title: &str) -> bool {
    title.to_lowercase().contains(&query.trim().to_lowercase())
}

/// Leaves in the list only what is being searched, while it is typed.
pub(super) fn snapshot_search(ui: &Rc<Ui>) {
    let entry = ui.search_entry.clone();
    ui.snap_list.set_filter_func(move |row| {
        row.downcast_ref::<adw::ActionRow>().is_none_or(|row| found(&entry.text(), &row.title()))
    });
    let weak = Rc::downgrade(ui);
    ui.search_entry.connect_changed(move |_| {
        if let Some(ui) = weak.upgrade() {
            ui.snap_list.invalidate_filter();
            update_not_found(&ui);
        }
    });

    // Also from the sidebar; the open snapshot has its own search
    let shortcuts = gtk::ShortcutController::new();
    let weak = Rc::downgrade(ui);
    shortcuts.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("<Control>f"),
        Some(gtk::CallbackAction::new(move |_, _| match weak.upgrade() {
            Some(ui) if ui.open_snapshot.get().is_none() => {
                start_search(&ui);
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        })),
    ));
    shortcuts.set_scope(gtk::ShortcutScope::Managed);
    ui.snap_page.add_controller(shortcuts);
}

fn update_not_found(ui: &Ui) {
    let query = ui.search_entry.text();
    ui.not_found.set_visible(!query.is_empty() && !ui.list_rows.borrow().iter().any(|r| found(&query, &r.row.title())));
}

fn start_search(ui: &Ui) {
    if ui.current_config().is_some() {
        ui.search_bar.set_search_mode(true);
        ui.search_entry.grab_focus();
        ui.search_entry.select_region(0, -1);
    }
}

/// Also what is still being added to the list. While searching, only what is found.
pub(super) fn select_all(ui: &Rc<Ui>) {
    let Some(cfg) = ui.current_config() else { return };
    let rows = match ui.listed_snapshots.borrow().as_ref() {
        // Right after changing configuration, the list is still that of the previous one
        Some((name, rows)) if *name == cfg && ui.snap_list.first_child().is_some() => group(rows.clone()),
        _ => return,
    };
    ui.selected_cfg.replace(Some(cfg));
    let query = ui.search_entry.text();
    ui.selected.borrow_mut().extend(rows.into_iter()
        .filter(|(pre, post)| found(&query, &title_of(pre, post)))
        .map(|(pre, post)| (pre.number, (pre, post))));
    for r in ui.list_rows.borrow().iter().filter(|r| found(&query, &r.row.title())) {
        r.check.set_active(true);
    }
    update_selection(ui);
}

/// The `sel` actions, the menu of the empty space of the list and its keys.
pub(super) fn selection_actions(ui: &Rc<Ui>, view: &adw::ToolbarView, list: &gtk::ScrolledWindow) {
    let group = &ui.selection_group;
    let add = |name: &str, f: fn(&Rc<Ui>)| {
        let a = gio::SimpleAction::new(name, None);
        let weak = Rc::downgrade(ui);
        a.connect_activate(move |_, _| {
            if let Some(ui) = weak.upgrade() { f(&ui) }
        });
        group.add_action(&a);
    };
    add("all", select_all);
    add("none", clear_selection);
    add("compare", multicompare_selected);
    add("history", changelog_selected);
    add("delete", delete_selected);
    let cleanup = gio::SimpleAction::new("cleanup", Some(glib::VariantTy::STRING));
    let weak = Rc::downgrade(ui);
    cleanup.connect_activate(move |_, value| {
        if let (Some(ui), Some(value)) = (weak.upgrade(), value.and_then(|v| v.get::<String>())) {
            cleanup_selected(&ui, value);
        }
    });
    group.add_action(&cleanup);
    // On the widgets that open the menus (also each row): GTK does not always find
    // a group of the page from the rows until the window changes its layout
    list.insert_action_group("sel", Some(group));

    let weak = Rc::downgrade(ui);
    attach_context_menu(list, move || {
        let Some(ui) = weak.upgrade() else { return gio::Menu::new() };
        let selected = ui.selected.borrow();
        if selected.is_empty() {
            let menu = gio::Menu::new();
            menu.append_section(None, &select_items("sel", 0));
            return menu;
        }
        snapshot_context_menu(selected.len(), count(&selected), selected.values().any(|(_, post)| post.is_some()))
    });

    let weak = Rc::downgrade(ui);
    let keys = page_keys(move |key, mods| {
        use gtk::gdk::{Key, ModifierType};
        let Some(ui) = weak.upgrade() else { return false };
        let (ctrl, shift, alt) = (
            mods.contains(ModifierType::CONTROL_MASK),
            mods.contains(ModifierType::SHIFT_MASK),
            mods.contains(ModifierType::ALT_MASK),
        );
        match key {
            Key::a | Key::A if ctrl && shift => clear_selection(&ui),
            Key::a if ctrl => select_all(&ui),
            Key::f if ctrl => start_search(&ui),
            // Both ask for confirmation
            Key::Delete if !ui.selected.borrow().is_empty() => delete_selected(&ui),
            Key::Delete if activate_on_focus(&ui.window, "snap.delete") => (),
            Key::Return if alt && activate_on_focus(&ui.window, "snap.edit") => (),
            _ => return false,
        }
        true
    });
    view.add_controller(keys);
}

/// Opens the selected snapshots side by side.
pub(super) fn multicompare_selected(ui: &Rc<Ui>) {
    let Some(cfg) = ui.selected_cfg.borrow().clone() else { return };
    if ui.current_config().as_deref() != Some(cfg.as_str()) {
        return;
    }
    let numbers = ui.selected.borrow().values().flat_map(|(pre, post)| {
        std::iter::once(pre.number).chain(post.iter().map(|snapshot| snapshot.number))
    }).collect();
    crate::multicompare::open(ui, &cfg, numbers);
}

/// The changelog between the two selected snapshots, on top of their comparison.
pub(super) fn changelog_selected(ui: &Rc<Ui>) {
    let Some(cfg) = ui.selected_cfg.borrow().clone() else { return };
    if ui.current_config().as_deref() != Some(cfg.as_str()) {
        return;
    }
    // In number order: from the first one to the end of the second one
    let chosen: Vec<(Snapshot, Option<Snapshot>)> = ui.selected.borrow().values().cloned().collect();
    let [(old, _), (pre, post)] = chosen.as_slice() else { return };
    let new = post.as_ref().unwrap_or(pre).clone();
    crate::browser::push_detail_at(ui, &cfg, old, &Some(new), Some(("/".into(), crate::browser::ExplorerAction::Action("history"))));
}

/// Changes the cleanup algorithm of the selected snapshots.
pub(super) fn cleanup_selected(ui: &Rc<Ui>, value: String) {
    let Some(cfg) = ui.selected_cfg.borrow().clone() else { return };
    if ui.current_config().as_deref() != Some(cfg.as_str()) {
        clear_selection(ui);
        return ui.toast(crate::i18n::tr("The selection was from another configuration and has been discarded"));
    }
    let chosen: Vec<(Snapshot, Option<Snapshot>)> = ui.selected.borrow().values().cloned().collect();
    let ui = ui.clone();
    glib::spawn_future_local(async move {
        // One modification at a time per configuration: two that read the same data
        // at the same time would overwrite each other when saving
        let Some(_lock) = lock_config(&ui, &cfg) else { return };
        let (proxy, _held) = match snapper::hold(&cfg).await {
            Ok(held) => held,
            Err(e) => return ui.toast(&e),
        };
        // “Unchanged pre/post pair” does not apply to single snapshots
        let (valid, single): (Vec<_>, Vec<_>) = chosen.iter().cloned().partition(|(_, post)| value != "empty-pre-post" || post.is_some());
        let skipped = single.len();
        // Only the cleanup: the rest is read again (it may have changed elsewhere)
        let edit = settings::SnapshotEdit { cleanup: Some(value.clone()), ..Default::default() };
        let snaps: Vec<(Snapshot, bool)> =
            valid.into_iter().flat_map(|(pre, post)| std::iter::once((pre, true)).chain(post.map(|p| (p, false)))).collect();
        if let Err(e) = settings::save_edit(&proxy, &cfg, &snaps, &edit, None).await {
            ui.toast(&snapper::describe_error(&e));
            reload(&ui);
            return;
        }
        let changed = snaps.len();
        let name = snapper::cleanup_info(&value).1;
        let mut msg = crate::trnf!("Cleanup “{name}” on {n} snapshot", "Cleanup “{name}” on {n} snapshots", changed, name = name, n = changed);
        if skipped > 0 {
            msg.push_str(&crate::trf!(" ({skipped} unchanged: not pre/post pairs)", skipped = skipped));
        }
        ui.toast(&msg);
        clear_done(&ui, &cfg, &chosen);
        reload(&ui);
    });
}

/// Deletes the selected snapshots with a single snapper call.
pub(super) fn delete_selected(ui: &Rc<Ui>) {
    let Some(cfg) = ui.selected_cfg.borrow().clone() else { return };
    // The numbers are only valid in the configuration where they were selected
    if ui.current_config().as_deref() != Some(cfg.as_str()) {
        clear_selection(ui);
        return ui.toast(crate::i18n::tr("The selection was from another configuration and has been discarded"));
    }
    let chosen: Vec<(Snapshot, Option<Snapshot>)> = ui.selected.borrow().values().cloned().collect();
    if chosen.is_empty() {
        return;
    }
    let shown: Vec<Snapshot> = chosen
        .iter()
        .flat_map(|(pre, post)| std::iter::once(pre.clone()).chain(post.clone()))
        .collect();
    let mut lines: Vec<String> = chosen
        .iter()
        .take(8)
        .map(|(pre, post)| format!("{} {}", numbers_label(pre, post), title_of(pre, post)))
        .collect();
    if chosen.len() > 8 {
        lines.push(crate::trf!("… and {arg0} more", arg0 = chosen.len() - 8));
    }
    let kept = shown.iter().filter(|s| s.cleanup.is_empty()).count();
    let mut body = crate::trf!("The following will be permanently deleted:\n\n{arg0}", arg0 = lines.join("\n"));
    if kept > 0 {
        body.push_str(&crate::trnf!("\n\n{n} snapshot is marked to be kept.", "\n\n{n} snapshots are marked to be kept.", kept, n = kept));
    }
    let heading = crate::trnf!("Delete {n} snapshot?", "Delete {n} snapshots?", shown.len(), n = shown.len());
    let dialog = adw::AlertDialog::new(Some(&heading), Some(&body));
    dialog.add_responses(&[("cancel", crate::i18n::tr("_Cancel")), ("delete", crate::i18n::tr("_Delete"))]);
    dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let wait = wait_check(ui, &cfg, &dialog);

    let ui = ui.clone();
    glib::spawn_future_local(async move {
        if dialog.choose_future(Some(&ui.window)).await != "delete" {
            return;
        }
        match delete_and_verify(&ui, &cfg, &shown).await {
            Ok(msg) => {
                ui.toast(&msg);
                wait_for_space(&ui, &cfg, &wait);
                clear_done(&ui, &cfg, &chosen);
                reload(&ui);
            }
            Err(e) => {
                ui.toast(&e);
                reload(&ui);
            }
        }
    });
}

/// Select or deselect everything, for the context menus (`PREFIX.all`, `PREFIX.none`).
pub(crate) fn select_items(prefix: &str, selected: usize) -> gio::Menu {
    use crate::i18n::tr;
    let section = gio::Menu::new();
    crate::menu::append(&section, tr("Select all"), &format!("{prefix}.all"), "edit-select-all-symbolic");
    if selected > 0 {
        crate::menu::append(&section, tr("Deselect all"), &format!("{prefix}.none"), "edit-clear-all-symbolic");
    }
    section
}

/// Menu of a snapshot or, if `n` is not 0, of the `selected` rows together, which are `n` snapshots.
/// `pairs`: whether there is a pre/post pair among them.
pub(super) fn snapshot_context_menu(selected: usize, n: usize, pairs: bool) -> gio::Menu {
    use crate::i18n::tr;
    let all = n != 0;
    let menu = gio::Menu::new();
    let actions = gio::Menu::new();
    if all {
        crate::menu::append(&actions, &crate::trnf!("Compare {n} snapshot", "Compare {n} snapshots", n, n = n), "sel.compare", "view-dual-symbolic");
        if selected == 2 {
            crate::menu::append(&actions, tr("Changelog"), "sel.history", "view-list-bullet-symbolic");
        }
        crate::menu::append(&actions, &crate::trnf!("Delete {n} snapshot…", "Delete {n} snapshots…", n, n = n), "sel.delete", "user-trash-symbolic");
    } else {
        crate::menu::append(&actions, tr("Compare"), "snap.multicompare", "view-dual-symbolic");
        crate::menu::append(&actions, tr("Properties"), "snap.edit", "document-properties-symbolic");
        crate::menu::append(&actions, tr("Delete"), "snap.delete", "user-trash-symbolic");
    }
    menu.append_section(None, &actions);
    let cleanup = gio::Menu::new();
    let options = cleanup_options(if all { "sel.cleanup" } else { "snap.cleanup" }, pairs);
    crate::menu::append_submenu(&cleanup, tr("Cleanup"), &options, "user-trash-full-symbolic");
    menu.append_section(None, &cleanup);
    if !all {
        let explore = gio::Menu::new();
        crate::menu::append(&explore, tr("Explore in Files"), "snap.explore", "folder-symbolic");
        menu.append_section(None, &explore);
    }
    menu.append_section(None, &select_items("sel", selected));
    menu
}

/// The menu entry to go back to a whole snapshot: how is asked afterwards (see `go_back`).
pub(crate) fn rollback_label() -> String {
    crate::i18n::tr("_Roll back to this snapshot").replace('_', "") + "…"
}

/// What is done with the snapshot as a whole. On Btrfs, also a copy; `default`: also start from it.
fn whole_items(btrfs: bool, default: bool) -> gio::Menu {
    use crate::i18n::tr;
    let section = gio::Menu::new();
    if btrfs {
        crate::menu::append(&section, tr("New snapshot from this one…"), "snap.copy", "list-add-symbolic");
    }
    crate::menu::append(&section, &rollback_label(), "snap.rollback", "edit-undo-symbolic");
    if btrfs && default {
        crate::menu::append(&section, tr("Set as default"), "snap.default", "system-reboot-symbolic");
    }
    section
}

pub(super) fn cleanup_options(action: &str, include_pair: bool) -> gio::Menu {
    let section = gio::Menu::new();
    for (value, _, label, _) in snapper::CLEANUP_ALGORITHMS {
        if *value == "empty-pre-post" && !include_pair {
            continue;
        }
        let label = crate::i18n::tr(label);
        // Among several snapshots, it only applies to the pairs
        let label = if *value == "empty-pre-post" && action == "sel.cleanup" {
            crate::trf!("{label} (pairs only)", label = label)
        } else {
            label.to_string()
        };
        let item = gio::MenuItem::new(Some(&label), None);
        item.set_action_and_target_value(Some(action), Some(&value.to_variant()));
        section.append_item(&item);
    }
    section
}

pub(super) fn cleanup_menu(pre: &Snapshot, post: &Option<Snapshot>) -> gio::Menu {
    let options = cleanup_options("snap.cleanup", post.is_some() || pre.cleanup == "empty-pre-post");
    let menu = gio::Menu::new();
    menu.append_section(Some(crate::i18n::tr("Automatic cleanup")), &options);
    menu
}

/// Button with the snapshot's cleanup algorithm and a menu to change it.
/// Uses the `snap.*` actions inserted in the row.
/// Icon only where the list is narrow, so the row fits.
pub(super) fn cleanup_button(pre: &Snapshot, post: &Option<Snapshot>, ui: &Ui) -> gtk::MenuButton {
    let (short, long, icon) = snapper::cleanup_info(&pre.cleanup);
    let child = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let label = gtk::Label::new(Some(short));
    // A narrow window, or the list in the middle column
    let (split, columns) = (ui.split.downgrade(), ui.columns.downgrade());
    let update = glib::clone!(#[weak] label, move || {
        let (Some(split), Some(columns)) = (split.upgrade(), columns.upgrade()) else { return };
        label.set_visible(!split.is_collapsed() && columns.is_collapsed());
    });
    update();
    let ids: Vec<_> = [&ui.split, &ui.columns]
        .map(|s| (s.downgrade(), s.connect_collapsed_notify(glib::clone!(#[strong] update, move |_| update()))))
        .into();
    // The split views outlive the rows
    let ids = RefCell::new(ids);
    label.connect_destroy(move |_| {
        for (split, id) in ids.take() {
            if let Some(split) = split.upgrade() { split.disconnect(id) }
        }
    });
    child.append(&gtk::Image::from_icon_name(icon));
    child.append(&label);
    let button = gtk::MenuButton::builder()
        .child(&child)
        .tooltip_text(crate::trf!("Cleanup: {long}", long = long))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    // Made when it opens: with one menu per row, moving the list to another
    // column (resizing the window) took longer each time
    let menu = cleanup_menu(pre, post);
    button.set_create_popup_func(move |button| {
        button.set_popover(Some(&gtk::PopoverMenu::from_model(Some(&menu))));
    });
    button
}

/// Actions of a snapshot in the list: compare, edit, cleanup, explore, delete.
pub(super) fn snapshot_actions(
    ui: &Rc<Ui>,
    cfg: &str,
    pre: &Snapshot,
    post: &Option<Snapshot>,
    mounted: &[u32],
) -> gio::SimpleActionGroup {
    let group = gio::SimpleActionGroup::new();
    let lvm = crate::browser::is_separate(ui, cfg);
    let shown = snapper::Shown::new(&pre.subvolume, lvm, std::iter::once(pre).chain(post.iter()).cloned());
    let add = |name: &str, f: Box<dyn Fn()>| {
        let a = gio::SimpleAction::new(name, None);
        a.connect_activate(move |_, _| f());
        group.add_action(&a);
    };
    {
        let (ui, cfg) = (ui.clone(), cfg.to_owned());
        let numbers: Vec<_> = std::iter::once(pre.number).chain(post.iter().map(|snapshot| snapshot.number)).collect();
        add("multicompare", Box::new(move || crate::multicompare::open(&ui, &cfg, numbers.clone())));
    }
    {
        let (ui, cfg, pre, post) = (ui.clone(), cfg.to_string(), pre.clone(), post.clone());
        add("edit", Box::new(move || settings::snapshot_properties_dialog(&ui, &cfg, &pre, &post)));
    }
    {
        let (ui, cfg, pre, post) = (ui.clone(), cfg.to_string(), pre.clone(), post.clone());
        add("delete", Box::new(move || confirm_delete(&ui, &cfg, &pre, &post)));
    }
    {
        let (ui, cfg, shown) = (ui.clone(), cfg.to_string(), shown.clone());
        let number = post.as_ref().map(|p| p.number).unwrap_or(pre.number);
        add("explore", Box::new(move || launch_in_snapshot(&ui, &cfg, &shown, number, "/", crate::browser::Launch::Open)));
    }
    {
        // Of a pair, the later one, as when exploring
        let (ui, number) = (ui.clone(), post.as_ref().map_or(pre.number, |p| p.number));
        add("copy", Box::new(move || create_dialog_from(&ui, number)));
    }
    {
        // Of a pair, the earlier one, as when restoring
        let (ui, cfg, pre) = (ui.clone(), cfg.to_string(), pre.clone());
        let shown = snapper::Shown::new(&pre.subvolume, lvm, [pre.clone()]);
        add("rollback", Box::new(move || {
            let undo: Rc<dyn Fn()> = {
                let (ui, cfg, pre) = (ui.clone(), cfg.clone(), pre.clone());
                // It needs the comparison: its page opens and asks there
                Rc::new(move || {
                    let action = crate::browser::ExplorerAction::Action("undo-all");
                    crate::browser::push_detail_at(&ui, &cfg, &pre, &None, Some(("/".into(), action)));
                })
            };
            crate::browser::go_back(&ui, &cfg, (pre.number, shown.clone()), None, undo);
        }));
    }
    {
        let (ui, cfg, pre) = (ui.clone(), cfg.to_string(), pre.clone());
        add("default", Box::new(move || confirm_default(&ui, &cfg, &pre)));
    }
    {
        let (ui, cfg, shown, numbers) = (ui.clone(), cfg.to_string(), shown.clone(), mounted.to_vec());
        add(
            "umount",
            Box::new(move || {
                let (ui, cfg, shown, numbers) = (ui.clone(), cfg.clone(), shown.clone(), numbers.clone());
                let working = super::working(&ui);
                glib::spawn_future_local(async move {
                    let _working = working;
                    let (proxy, _held) = match snapper::hold(&cfg).await {
                        Ok(held) => held,
                        Err(e) => return ui.toast(&e),
                    };
                    let same = async { shown.only(&numbers)?.check(&proxy, &cfg).await };
                    if let Err(e) = same.await {
                        reload(&ui);
                        return ui.toast(&snapper::describe_error(&e));
                    }
                    for n in &numbers {
                        if let Err(e) = proxy.umount_snapshot(&cfg, *n, true).await {
                            reload(&ui);
                            return ui.toast(&snapper::describe_error(&e));
                        }
                    }
                    ui.toast(crate::i18n::tr("Snapshot unmounted"));
                    reload(&ui);
                });
            }),
        );
    }

    let action = gio::SimpleAction::new_stateful(
        "cleanup",
        Some(glib::VariantTy::STRING),
        &pre.cleanup.to_variant(),
    );
    let (ui, cfg, pre, post) = (ui.clone(), cfg.to_string(), pre.clone(), post.clone());
    action.connect_activate(move |a, value| {
        let Some(value) = value.and_then(|v| v.get::<String>()) else { return };
        if value == pre.cleanup {
            return;
        }
        a.set_state(&value.to_variant());
        let (ui, cfg, pre, post) = (ui.clone(), cfg.clone(), pre.clone(), post.clone());
        glib::spawn_future_local(async move {
            // One modification at a time per configuration (see cleanup_selected)
            let Some(_lock) = lock_config(&ui, &cfg) else { return reload(&ui) };
            let (proxy, _held) = match snapper::hold(&cfg).await {
                Ok(held) => held,
                Err(e) => {
                    reload(&ui);
                    return ui.toast(&e);
                }
            };
            // Only the cleanup: the rest is read again (it may have changed elsewhere)
            let edit = settings::SnapshotEdit { cleanup: Some(value.clone()), ..Default::default() };
            let snaps: Vec<(Snapshot, bool)> =
                std::iter::once((pre.clone(), true)).chain(post.iter().map(|p| (p.clone(), false))).collect();
            if let Err(e) = settings::save_edit(&proxy, &cfg, &snaps, &edit, None).await {
                reload(&ui);
                return ui.toast(&snapper::describe_error(&e));
            }
            ui.toast(&crate::trf!("{arg0}: cleanup “{arg1}”", arg0 = numbers_label(&pre, &post), arg1 = snapper::cleanup_info(&value).1));
            reload(&ui);
        });
    });
    group.add_action(&action);
    group
}

/// Opens `path` of snapshot `number` with snapper's “mount” (a user request:
/// it stays mounted until “Unmount”, as with `snapper mount`), if it still is the one `shown`.
pub(crate) fn launch_in_snapshot(
    ui: &Rc<Ui>, cfg: &str, shown: &snapper::Shown, number: u32, path: &str, how: crate::browser::Launch,
) {
    let weak = Rc::downgrade(ui);
    let failed = move |e: &str| if let Some(ui) = weak.upgrade() { ui.toast(e) };
    launch_in_snapshot_for(ui, ui.window.upcast_ref(), cfg, shown, (number, path), how, failed);
}

/// `failed`: says it in the window of `parent`.
pub(crate) fn launch_in_snapshot_for(
    ui: &Rc<Ui>, parent: &gtk::Window, cfg: &str, shown: &snapper::Shown, (number, path): (u32, &str),
    how: crate::browser::Launch, failed: impl Fn(&str) + 'static,
) {
    let Some(proxy) = ui.proxy() else { return };
    let (ui, cfg, path, shown) = (ui.clone(), cfg.to_string(), path.to_string(), shown.clone());
    let parent = parent.downgrade();
    glib::spawn_future_local(async move {
        match snapper::mount(&proxy, &cfg, &shown, number, true).await {
            Ok(base) => {
                // If snapper had to mount it, make “Unmount” show up
                if shown.lvm && ui.current_config().as_deref() == Some(cfg.as_str()) {
                    reload(&ui);
                }
                let Some(parent) = parent.upgrade() else { return };
                let file = gio::File::for_path(crate::changes::join(&base, &path));
                let launcher = gtk::FileLauncher::new(Some(&file));
                let res = match how {
                    crate::browser::Launch::Open => launcher.launch_future(Some(&parent)).await,
                    crate::browser::Launch::Containing => launcher.open_containing_folder_future(Some(&parent)).await,
                };
                if let Err(e) = res {
                    failed(&e.to_string());
                }
            }
            Err(e) => failed(&snapper::describe_error(&e)),
        }
    });
}
