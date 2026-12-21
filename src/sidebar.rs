//! The sidebar of Snapper configurations and the saved window size.
use super::*;

// ── Persistent window size (~/.config/snapper-gtk/window.ini) ──

pub(super) fn state_file() -> std::path::PathBuf {
    glib::user_config_dir().join("snapper-gtk").join("window.ini")
}

pub(super) fn restore_window_state(window: &adw::ApplicationWindow) {
    let kf = glib::KeyFile::new();
    if kf.load_from_file(state_file(), glib::KeyFileFlags::NONE).is_err() {
        return;
    }
    let width = kf.integer("window", "width").unwrap_or(960);
    let height = kf.integer("window", "height").unwrap_or(640);
    window.set_default_size(width.max(360), height.max(294));
    if kf.boolean("window", "maximized").unwrap_or(false) {
        window.maximize();
    }
}

pub(super) fn save_window_state(window: &adw::ApplicationWindow) {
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

/// Keep the mount path and summary independent when the sidebar is narrow.
pub(crate) struct SidebarRow {
    pub(super) row: gtk::ListBoxRow,
    pub(super) summary: gtk::Label,
    pub(super) busy: gtk::Spinner,
    pub(super) timeline: gtk::Image,
    pub(super) locked: gtk::Image,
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

        SidebarRow { row, summary, busy, timeline, locked }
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
    section
}

/// Shows or hides the activity indicator of a configuration.
pub(super) fn show_busy(ui: &Rc<Ui>, cfg: &str) {
    let busy = ui.busy_configs.borrow().contains(cfg);
    if let Some(r) = ui.sidebar_rows.borrow().get(cfg) {
        r.busy.set_visible(busy);
        r.busy.set_spinning(busy);
    }
}

/// Updates the snapshot count, permission and timeline snapshots of a row.
pub(crate) fn refresh_sidebar_row(ui: &Rc<Ui>, cfg: &str) {
    let Some(proxy) = ui.proxy() else { return };
    let (ui, cfg) = (ui.clone(), cfg.to_string());
    glib::spawn_future_local(async move {
        let listed = proxy.list_snapshots(&cfg).await;
        let timeline = match proxy.get_config(&cfg).await {
            Ok(c) => {
                let timeline = c.attrs.get("TIMELINE_CREATE").map(|v| v == "yes");
                if let Some(old) = ui.configs.borrow_mut().iter_mut().find(|old| old.name == cfg) {
                    old.attrs = c.attrs;
                }
                timeline
            }
            Err(_) => None,
        };
        update_sidebar(ui.as_ref(), &cfg, &listed, timeline);
    });
}

pub(super) fn update_sidebar(ui: &Ui, cfg: &str, listed: &zbus::Result<Vec<Snapshot>>, timeline: Option<bool>) {
    let rows = ui.sidebar_rows.borrow();
    let Some(r) = rows.get(cfg) else { return };
    let configs = ui.configs.borrow();
    let Some(config) = configs.iter().find(|c| c.name == cfg) else { return };
    let summary = match listed {
        Ok(snaps) => {
            // #0 represents the live system.
            let n = snaps.iter().filter(|s| s.number != 0).count();
            sidebar_summary(config, &crate::trnf!("{n} snapshot", "{n} snapshots", n, n = n))
        }
        Err(e) if snapper::is_permission_error(e) => {
            sidebar_summary(config, crate::i18n::tr("No permission"))
        }
        Err(_) => sidebar_summary(config, "—"),
    };
    r.summary.set_label(&summary);
    r.summary.set_tooltip_text(Some(&summary));
    drop(configs);
    r.timeline.set_visible(timeline == Some(true));
    let access = !matches!(listed, Err(e) if snapper::is_permission_error(e));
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
pub(crate) fn confirm_cleanup_now(ui: &Rc<Ui>, cfg: &str, algo: &str) {
    let what = match algo {
        "number" => crate::i18n::tr("snapshots with “By number” cleanup that exceed the number limits"),
        "timeline" => crate::i18n::tr("timeline snapshots that exceed the hourly, daily, monthly and yearly limits"),
        _ => crate::i18n::tr("pre/post pairs with “If unchanged” cleanup that have no changes"),
    };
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
        let Some(_lock) = lock_config(&ui, &cfg) else { return };
        let proxy = ui.proxy();
        // By numbers, not by count: that way it does not count what is created meanwhile
        let numbers = |list: zbus::Result<Vec<Snapshot>>| {
            list.ok().map(|l| l.iter().map(|s| s.number).filter(|n| *n != 0).collect::<std::collections::HashSet<u32>>())
        };
        let before = match &proxy {
            Some(p) => numbers(p.list_snapshots(&cfg).await),
            None => None,
        };
        let op = ui.ops.start(&crate::trf!("Cleaning up “{cfg}”", cfg = cfg));
        op.progress(0, 0, snapper::cleanup_info(&algo).1);
        // Without permission in snapperd, use the administrator session
        let admin = !ui.config_access.borrow().get(&cfg).copied().unwrap_or(true);
        let res = snapper::cleanup_now(&cfg, &algo, admin).await;
        let after = match &proxy {
            Some(p) => numbers(p.list_snapshots(&cfg).await),
            None => None,
        };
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
        if ui.current_config().as_deref() == Some(cfg.as_str()) {
            reload(&ui);
        }
        refresh_sidebar_row(&ui, &cfg);
    });
}
