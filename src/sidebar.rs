//! The sidebar of Snapper configurations and the saved window size.
use super::*;

// ── Persistent window size (~/.config/snapper-gtk/window.ini) ──

pub(super) fn state_file() -> std::path::PathBuf {
    glib::user_config_dir().join("snapper-gtk").join("window.ini")
}

pub(super) fn restore_window_state(window: &adw::ApplicationWindow) {
    let kf = glib::KeyFile::new();
    // The tour has the usual size, which leaves room for what it says
    if crate::demo::is_on() || kf.load_from_file(state_file(), glib::KeyFileFlags::NONE).is_err() {
        return;
    }
    let width = kf.integer("window", "width").unwrap_or(960);
    let height = kf.integer("window", "height").unwrap_or(640);
    window.set_default_size(width.max(MIN_WIDTH), height.max(294));
    if kf.boolean("window", "maximized").unwrap_or(false) {
        window.maximize();
    }
}

pub(super) fn save_window_state(window: &adw::ApplicationWindow) {
    if crate::demo::is_on() {
        return;
    }
    let kf = glib::KeyFile::new();
    // default_size() is the unmaximized size, which is the one worth saving
    let (width, height) = window.default_size();
    kf.set_integer("window", "width", width);
    kf.set_integer("window", "height", height);
    kf.set_boolean("window", "maximized", window.is_maximized());

    let path = state_file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = kf.save_to_file(path);
}

// ── Hidden configurations (~/.config/snapper-gtk/sidebar.ini) ──

fn hidden_file() -> std::path::PathBuf {
    state_file().with_file_name("sidebar.ini")
}

/// The hidden configurations and whether to show them anyway.
pub(super) fn load_hidden() -> (std::collections::BTreeSet<String>, bool) {
    let kf = glib::KeyFile::new();
    if crate::demo::is_on() || kf.load_from_file(hidden_file(), glib::KeyFileFlags::NONE).is_err() {
        return Default::default();
    }
    let names = kf.keys("hidden").map(|keys| {
        keys.iter().filter_map(|k| kf.string("hidden", k.as_str()).ok()).map(String::from).collect()
    }).unwrap_or_default();
    (names, kf.boolean("sidebar", "show-hidden").unwrap_or(false))
}

pub(super) fn save_hidden(ui: &Ui) {
    if crate::demo::is_on() {
        return; // it only has the names of the example
    }
    let kf = glib::KeyFile::new();
    for (i, name) in ui.hidden_configs.borrow().iter().enumerate() {
        kf.set_string("hidden", &i.to_string(), name);
    }
    kf.set_boolean("sidebar", "show-hidden", ui.show_hidden.get());
    let path = hidden_file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = kf.save_to_file(path) {
        ui.toast(&crate::trf!("Could not save settings: {e}", e = e));
    }
}

/// Drops the names that no longer exist; says whether there were any.
pub(super) fn forget_missing(hidden: &mut std::collections::BTreeSet<String>, configs: &[Config]) -> bool {
    let before = hidden.len();
    hidden.retain(|n| configs.iter().any(|c| c.name == *n));
    hidden.len() != before
}

/// The configuration to open: `wanted` if it is shown or else the first shown.
pub(super) fn visible_choice(
    configs: &[Config], hidden: &std::collections::BTreeSet<String>, show_hidden: bool, wanted: Option<&str>,
) -> Option<usize> {
    let shown = |c: &Config| show_hidden || !hidden.contains(&c.name);
    configs.iter().position(|c| Some(c.name.as_str()) == wanted && shown(c)).or_else(|| configs.iter().position(shown))
}

/// Shows or hides the rows and leaves one of those shown open: `select`,
/// the current one or the first.
pub(super) fn apply_hidden(ui: &Rc<Ui>, select: Option<String>) {
    let show = ui.show_hidden.get();
    for (name, r) in ui.sidebar_rows.borrow().iter() {
        let hidden = ui.hidden_configs.borrow().contains(name);
        r.row.set_visible(show || !hidden);
        r.row.set_opacity(if hidden { 0.6 } else { 1.0 });
    }
    let wanted = select.or_else(|| ui.current_config());
    let choice = visible_choice(&ui.configs.borrow(), &ui.hidden_configs.borrow(), show, wanted.as_deref());
    let row = choice.and_then(|i| ui.config_list.row_at_index(i as i32));
    if row.is_some() {
        ui.config_list.select_row(row.as_ref());
    } else if !ui.configs.borrow().is_empty() {
        close_configuration(ui);
        ui.show_status(
            "view-conceal-symbolic",
            crate::i18n::tr("All subvolumes are hidden"),
            crate::i18n::tr("Show hidden subvolumes"),
        );
    }
}

/// Nothing open: neither the list, nor what was being read, nor the selection.
pub(super) fn close_configuration(ui: &Rc<Ui>) {
    ui.config_list.unselect_all();
    ui.config.replace(None);
    next_generation(&ui.generation);
    clear_selection(ui);
    ui.new_btn.set_sensitive(false);
    ui.settings_action.set_enabled(false);
    ui.snap_list.remove_all();
    ui.list_rows.borrow_mut().clear();
    ui.snap_page.set_title(crate::app_name());
    ui.close_detail();
}

/// Context menu of a configuration: edit, hide (or show again) and delete.
pub(super) fn sidebar_menu(ui: &Rc<Ui>, row: &gtk::ListBoxRow, cfg: &str) {
    let group = gio::SimpleActionGroup::new();
    let add = |name: &str, f: fn(&Rc<Ui>, &str)| {
        let a = gio::SimpleAction::new(name, None);
        let (weak, cfg) = (Rc::downgrade(ui), cfg.to_string());
        a.connect_activate(move |_, _| {
            if let Some(ui) = weak.upgrade() { f(&ui, &cfg) }
        });
        group.add_action(&a);
    };
    // The settings are those of the open configuration
    add("edit", |ui, cfg| {
        apply_hidden(ui, Some(cfg.to_string()));
        if ui.current_config().as_deref() == Some(cfg) {
            protected_dialog(ui, settings::config_dialog);
        }
    });
    add("hide", |ui, cfg| {
        {
            let mut hidden = ui.hidden_configs.borrow_mut();
            if !hidden.remove(cfg) {
                hidden.insert(cfg.to_string());
            }
        }
        save_hidden(ui);
        apply_hidden(ui, None);
    });
    add("delete", |ui, cfg| {
        let (ui, cfg) = (ui.clone(), cfg.to_string());
        glib::spawn_future_local(async move {
            if let Some(Err(e)) = settings::confirm_delete_config(&ui, &ui.window, &cfg).await {
                ui.toast(&e);
            }
        });
    });
    row.insert_action_group("config", Some(&group));
    let (weak, cfg) = (Rc::downgrade(ui), cfg.to_string());
    attach_context_menu(row, move || {
        use crate::i18n::tr;
        let menu = gio::Menu::new();
        let Some(ui) = weak.upgrade() else { return menu };
        crate::menu::append(&menu, tr("Edit"), "config.edit", "document-edit-symbolic");
        if ui.hidden_configs.borrow().contains(&cfg) {
            crate::menu::append(&menu, tr("Show"), "config.hide", "view-reveal-symbolic");
        } else {
            crate::menu::append(&menu, tr("Hide"), "config.hide", "view-conceal-symbolic");
        }
        crate::menu::append(&menu, tr("Delete"), "config.delete", "user-trash-symbolic");
        menu
    });
}

/// Keep the mount path and summary independent when the sidebar is narrow.
pub(crate) struct SidebarRow {
    pub(super) row: gtk::ListBoxRow,
    pub(super) summary: gtk::Label,
    pub(super) busy: gtk::Spinner,
    pub(super) timeline: gtk::Image,
    pub(super) locked: gtk::Image,
    /// When its last read was asked for: older answers are not shown.
    pub(super) asked: std::cell::Cell<i64>,
}

pub(super) fn sidebar_summary(config: &Config, status: &str) -> String {
    let fs = match config.attrs.get("FSTYPE").map(|s| s.trim()) {
        None | Some("") => return status.to_owned(),
        // As snapper names it, like lvm(xfs)
        Some(fs) => fs,
    };
    format!("{fs} · {status}")
}

impl SidebarRow {
    pub(super) fn new(c: &Config) -> Self {
        let content = gtk::Box::builder()
            .spacing(6)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(10)
            .margin_end(10)
            .build();
        let lines = gtk::Box::new(gtk::Orientation::Vertical, 2);
        lines.set_hexpand(true);
        content.append(&lines);
        let line = |text: &str, mode| {
            let label = gtk::Label::builder()
                .label(text)
                .xalign(0.0)
                .single_line_mode(true)
                .ellipsize(mode)
                .build();
            lines.append(&label);
            label
        };
        let name = line(&c.name, gtk::pango::EllipsizeMode::End);
        let path = line(&c.subvolume, gtk::pango::EllipsizeMode::Middle);
        path.set_tooltip_text(Some(&c.subvolume));
        let summary = line(&sidebar_summary(c, "…"), gtk::pango::EllipsizeMode::End);
        for label in [&path, &summary] {
            label.add_css_class("caption");
            label.add_css_class("dim-label");
        }
        let row = gtk::ListBoxRow::builder().child(&content).activatable(true).build();
        row.update_relation(&[gtk::accessible::Relation::LabelledBy(&[name.upcast_ref(), path.upcast_ref(), summary.upcast_ref()])]);
        let busy = gtk::Spinner::builder().visible(false).tooltip_text(crate::i18n::tr("Operation in progress")).build();
        let timeline = gtk::Image::builder()
            .icon_name("document-open-recent-symbolic")
            .tooltip_text(crate::i18n::tr("Timeline snapshots enabled"))
            .visible(false)
            .build();
        let locked = gtk::Image::builder()
            .icon_name("system-lock-screen-symbolic")
            .tooltip_text(crate::i18n::tr("No permission: your user is not in ALLOW_USERS or ALLOW_GROUPS"))
            .visible(false)
            .build();
        for w in [busy.upcast_ref::<gtk::Widget>(), timeline.upcast_ref(), locked.upcast_ref()] {
            w.add_css_class("dim-label");
            content.append(w);
        }
        busy.remove_css_class("dim-label");
        timeline.update_property(&[gtk::accessible::Property::Label(crate::i18n::tr("Timeline snapshots enabled"))]);
        locked.update_property(&[gtk::accessible::Property::Label(crate::i18n::tr("No permission"))]);

        SidebarRow { row, summary, busy, timeline, locked, asked: Default::default() }
    }
}

/// Snapper's three cleanup algorithms, as menu items.
pub(super) fn cleanup_now_items(prefix: &str) -> gio::Menu {
    let section = gio::Menu::new();
    for (algo, label) in [
        ("number", crate::i18n::tr("By number")),
        ("timeline", crate::i18n::tr("Timeline")),
        ("empty-pre-post", crate::i18n::tr("Unchanged pre/post pairs")),
    ] {
        let item = gio::MenuItem::new(Some(label), None);
        item.set_action_and_target_value(Some(&format!("{prefix}.cleanup-now")), Some(&algo.to_variant()));
        section.append_item(&item);
    }
    let menu = gio::Menu::new();
    menu.append_section(None, &section);
    let more = gio::Menu::new();
    let item = gio::MenuItem::new(Some(crate::i18n::tr("Free up space")), Some(&format!("{prefix}.free-space")));
    // On LVM, deleting snapshots frees their pool, not the filesystem
    item.set_attribute_value("hidden-when", Some(&"action-disabled".to_variant()));
    more.append_item(&item);
    menu.append_section(None, &more);
    menu
}

/// `snapper cleanup --free-space`: how much, of what and where.
pub(super) fn free_space_dialog(ui: &Rc<Ui>) {
    use crate::i18n::tr;
    let Some(cfg) = ui.current_config() else { return };
    let Some(subvolume) = ui.configs.borrow().iter().find(|c| c.name == cfg && c.is_btrfs()).map(|c| c.subvolume.clone()) else { return };
    let ui = ui.clone();
    glib::spawn_future_local(async move {
        const GIB: u64 = 1 << 30;
        // In the same units as what is typed
        let gib = |bytes| glib::format_size_full(bytes, glib::FormatSizeFlags::IEC_UNITS);
        let info = gio::File::for_path(&subvolume)
            .query_filesystem_info_future("filesystem::free,filesystem::size", glib::Priority::DEFAULT).await;
        let (free, size) = info.map_or((0, 0), |i| (i.attribute_uint64("filesystem::free"), i.attribute_uint64("filesystem::size")));
        let max = if size == 0 { 1 << 20 } else { (size / GIB).max(1) };
        let amount = adw::SpinRow::with_range(1.0, max as f64, 1.0);
        amount.set_title(tr("Free space to reach (GiB)"));
        if size > 0 {
            amount.set_subtitle(&crate::trf!("{free} free of {size}", free = gib(free), size = gib(size)));
        }
        amount.set_value(((free / GIB) + 10).min(max) as f64);
        let algorithms = ["all", "number", "timeline", "empty-pre-post"];
        let what = adw::ComboRow::builder()
            .title(tr("Cleanup"))
            .model(&gtk::StringList::new(&[tr("All"), tr("By number"), tr("Timeline"), tr("Unchanged pre/post pairs")]))
            .build();
        let everywhere = adw::SwitchRow::builder()
            .title(tr("Include the other configurations on this filesystem"))
            .build();
        let fields = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
        fields.append(&amount);
        fields.append(&what);
        fields.append(&everywhere);
        let dialog = adw::AlertDialog::new(
            Some(tr("Free up space")),
            Some(tr("Snapshots that exceed the limits in the settings will be deleted until there is enough free space. This cannot be undone.")),
        );
        dialog.set_extra_child(Some(&fields));
        dialog.add_responses(&[("cancel", tr("_Cancel")), ("clean", tr("_Clean up"))]);
        dialog.set_response_appearance("clean", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        if dialog.choose_future(Some(&ui.window)).await != "clean" {
            return;
        }
        let cleanup = snapper::Cleanup {
            algorithm: algorithms[what.selected() as usize].into(),
            free_space: Some(amount.value() as u32),
            path: everywhere.is_active().then(|| subvolume.clone()),
        };
        run_cleanup(&ui, &cfg, &subvolume, &cleanup).await;
    });
}

/// Shows or hides the activity indicator of a configuration.
pub(super) fn show_busy(ui: &Rc<Ui>, cfg: &str) {
    let busy = ui.busy_configs.borrow().contains(cfg);
    if let Some(r) = ui.sidebar_rows.borrow().get(cfg) {
        r.busy.set_visible(busy);
        r.busy.set_spinning(busy);
    }
}

/// Before reading what a row shows. `is_last_read` says later whether another read was asked for since.
pub(super) fn sidebar_read(ui: &Ui, cfg: &str) -> i64 {
    let mine = glib::monotonic_time();
    if let Some(row) = ui.sidebar_rows.borrow().get(cfg) {
        row.asked.set(mine);
    }
    mine
}

pub(super) fn is_last_read(ui: &Ui, cfg: &str, mine: i64) -> bool {
    ui.sidebar_rows.borrow().get(cfg).is_some_and(|row| row.asked.get() == mine)
}

/// Updates the snapshot count, permission and timeline snapshots of a row.
pub(crate) fn refresh_sidebar_row(ui: &Rc<Ui>, cfg: &str) {
    let Some(proxy) = ui.proxy() else { return };
    let (ui, cfg) = (ui.clone(), cfg.to_string());
    let mine = sidebar_read(&ui, &cfg);
    glib::spawn_future_local(async move {
        // #0 represents the live system
        let count = proxy.list_snapshots(&cfg).await.map(|rows| rows.iter().filter(|s| s.number != 0).count());
        let config = proxy.get_config(&cfg).await;
        if !is_last_read(&ui, &cfg, mine) {
            return;
        }
        let timeline = match config {
            Ok(c) => {
                let timeline = c.attrs.get("TIMELINE_CREATE").map(|v| v == "yes");
                if let Some(old) = ui.configs.borrow_mut().iter_mut().find(|old| old.name == cfg) {
                    old.attrs = c.attrs;
                }
                timeline
            }
            Err(_) => None,
        };
        update_sidebar(ui.as_ref(), &cfg, &count, timeline);
    });
}

pub(super) fn update_sidebar(ui: &Ui, cfg: &str, count: &zbus::Result<usize>, timeline: Option<bool>) {
    let rows = ui.sidebar_rows.borrow();
    let Some(r) = rows.get(cfg) else { return };
    let configs = ui.configs.borrow();
    let Some(config) = configs.iter().find(|c| c.name == cfg) else { return };
    let summary = match count {
        Ok(n) => sidebar_summary(config, &crate::trnf!("{n} snapshot", "{n} snapshots", *n, n = n)),
        Err(e) if snapper::is_permission_error(e) => {
            sidebar_summary(config, crate::i18n::tr("No permission"))
        }
        Err(_) => sidebar_summary(config, "—"),
    };
    r.summary.set_label(&summary);
    r.summary.set_tooltip_text(Some(&summary));
    drop(configs);
    r.timeline.set_visible(timeline == Some(true));
    let access = !matches!(count, Err(e) if snapper::is_permission_error(e));
    r.locked.set_visible(!access);
    ui.config_access.borrow_mut().insert(cfg.to_string(), access);
}

/// Same, grouping consecutive snapperd signals.
pub(super) fn schedule_sidebar_refresh(ui: &Rc<Ui>, cfg: &str) {
    if !ui.row_refresh_pending.borrow_mut().insert(cfg.to_string()) {
        return;
    }
    let (ui, cfg) = (ui.clone(), cfg.to_string());
    glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
        ui.row_refresh_pending.borrow_mut().remove(&cfg);
        refresh_sidebar_row(&ui, &cfg);
    });
}

/// Confirmation and `snapper cleanup ALGORITHM` on `cfg`.
/// What an algorithm deletes, for the question.
pub(super) fn cleanup_subject(algo: &str) -> &'static str {
    match algo {
        "number" => crate::i18n::tr("snapshots with “By number” cleanup that exceed the number limits"),
        "timeline" => crate::i18n::tr("timeline snapshots that exceed the hourly, daily, monthly and yearly limits"),
        _ => crate::i18n::tr("pre/post pairs with “If unchanged” cleanup that have no changes"),
    }
}

pub(crate) fn confirm_cleanup_now(ui: &Rc<Ui>, cfg: &str, algo: &str) {
    let Some(subvolume) = ui.subvolume(cfg) else { return };
    let what = cleanup_subject(algo);
    let dialog = adw::AlertDialog::new(
        Some(crate::i18n::tr("Clean up now?")),
        Some(&crate::trf!("In configuration “{cfg}”, {what} will be deleted according to its settings. This is the same as Snapper's automatic cleanup. This cannot be undone.", cfg = cfg, what = what)),
    );
    dialog.add_responses(&[("cancel", crate::i18n::tr("_Cancel")), ("clean", crate::i18n::tr("_Clean up"))]);
    dialog.set_response_appearance("clean", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let (ui, cfg, algo) = (ui.clone(), cfg.to_string(), algo.to_string());
    glib::spawn_future_local(async move {
        if dialog.choose_future(Some(&ui.window)).await != "clean" {
            return;
        }
        run_cleanup(&ui, &cfg, &subvolume, &snapper::Cleanup { algorithm: algo, ..Default::default() }).await;
    });
}

async fn run_cleanup(ui: &Rc<Ui>, cfg: &str, subvolume: &str, cleanup: &snapper::Cleanup) {
    // With `path`, snapper cleans up every configuration on that filesystem
    let affected: Vec<String> = match cleanup.path {
        Some(ref path) => {
            let mounts = std::fs::read("/proc/self/mountinfo").unwrap_or_default();
            ui.configs.borrow().iter()
                .filter(|c| c.is_btrfs() && snapper::may_share_disk(&mounts, path.as_ref(), c.subvolume.as_ref(), snapper::btrfs_of))
                .map(|c| c.name.clone()).collect()
        }
        None => vec![cfg.to_owned()],
    };
    let Some(_locks) = lock_configs(ui, &affected) else { return };
    // By numbers, not by count: that way it does not count what is created meanwhile
    let numbers = || async {
        let mut all = std::collections::HashSet::new();
        let proxy = ui.proxy()?;
        for name in &affected {
            all.extend(proxy.list_snapshots(name).await.ok()?.iter().filter(|s| s.number != 0).map(|s| (name.clone(), s.number)));
        }
        Some(all)
    };
    let before = numbers().await;
    let op = ui.ops.start(&crate::trf!("Cleaning up “{cfg}”", cfg = cfg));
    let label = match cleanup.free_space {
        Some(gib) => format!("≥ {gib} GiB"),
        None => snapper::cleanup_info(&cleanup.algorithm).1.to_string(),
    };
    op.progress(0, 0, &label);
    // Without permission in snapperd, use the administrator session
    let admin = !ui.config_access.borrow().get(cfg).copied().unwrap_or(true);
    let res = snapper::cleanup_now(cfg, subvolume, cleanup, admin).await;
    let after = numbers().await;
    let removed = match (before, after) {
        (Some(b), Some(a)) => match b.difference(&a).count() {
            0 => crate::i18n::tr("There was nothing to delete").to_string(),
            n => crate::trnf!("{n} snapshot deleted", "{n} snapshots deleted", n, n = n),
        },
        _ => crate::i18n::tr("Cleanup completed").to_string(),
    };
    match res {
        Ok(w) if w.trim().is_empty() => op.done(&removed),
        Ok(w) => op.warning(&crate::trf!("{removed}, with warnings", removed = removed), &w),
        Err(e) => op.failed(&e),
    }
    if ui.current_config().as_deref() == Some(cfg) {
        reload(ui);
    }
    for name in &affected {
        refresh_sidebar_row(ui, name);
    }
}
