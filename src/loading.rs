//! Reading the configurations and the snapshots, and keeping them up to date.

use super::*;

pub(crate) fn connect(ui: &Rc<Ui>) {
    let ui = ui.clone();
    glib::spawn_future_local(async move {
        ui.show_loading();

        let proxy = match snapper::connect().await {
            Ok(p) => p,
            Err(e) => return ui.show_error(crate::i18n::tr("Could not connect to snapperd"), &e),
        };
        ui.proxy.replace(Some(proxy.clone()));
        watch_signals(&ui, &proxy);

        let wanted = ui.wanted.borrow().as_ref().map(|(config, _)| config.clone());
        load_configs(&ui, wanted);
    });
}

/// (Re)loads the sidebar and selects `select`, the current one or the first.
/// Starts a configuration read: makes previous ones obsolete.
pub(crate) fn next_generation(c: &Cell<u64>) -> u64 {
    c.set(c.get().wrapping_add(1));
    c.get()
}

pub(crate) fn load_configs(ui: &Rc<Ui>, select: Option<String>) {
    let Some(proxy) = ui.proxy() else { return };
    let mine = next_generation(&ui.configs_generation);
    let ui = ui.clone();
    glib::spawn_future_local(async move {
        let res = proxy.list_configs().await;
        if ui.configs_generation.get() != mine {
            return; // another read was already requested
        }
        let mut configs = match res {
            Ok(c) => c,
            Err(e) => return ui.show_error(crate::i18n::tr("Could not read configurations"), &e),
        };
        // “root” first, the rest in alphabetical order
        configs.sort_by(|a, b| (a.name != "root", &a.name).cmp(&(b.name != "root", &b.name)));

        let select = select.or_else(|| ui.current_config());
        crate::admin::set_roots(&configs);
        ui.configs.replace(configs.clone());
        ui.config_list.remove_all();
        ui.sidebar_rows.borrow_mut().clear();
        for c in &configs {
            let row = SidebarRow::new(c);
            sidebar_menu(&ui, &row.row, &c.name);
            ui.config_list.append(&row.row);
            ui.sidebar_rows.borrow_mut().insert(c.name.clone(), row);
            show_busy(&ui, &c.name);
        }

        if configs.is_empty() {
            close_configuration(&ui);
            ui.show_status(
                "drive-harddisk-symbolic",
                crate::i18n::tr("No configurations"),
                crate::i18n::tr("Create one from the main menu → “New configuration…”"),
            );
        } else {
            // A configuration created later with the same name is not hidden
            if forget_missing(&mut ui.hidden_configs.borrow_mut(), &configs) {
                save_hidden(&ui);
            }
            apply_hidden(&ui, select);
            let current = ui.current_config();
            for c in &configs {
                if Some(&c.name) != current.as_ref() {
                    refresh_sidebar_row(&ui, &c.name);
                }
            }
        }
    });
}

/// Reloads the list when snapperd reports changes in the open configuration.
pub(crate) fn watch_signals(ui: &Rc<Ui>, proxy: &SnapperProxy<'static>) {
    // Snapper sends several signals in a row (e.g. a pre/post pair or a
    // multiple deletion): they are grouped into a single reload.
    fn on_change(ui: &Rc<Ui>, config: &str) {
        if ui.current_config().as_deref() != Some(config) {
            return schedule_sidebar_refresh(ui, config);
        }
        if ui.reload_pending.replace(true) {
            return;
        }
        let ui = ui.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
            ui.reload_pending.set(false);
            reload(&ui);
        });
    }

    let (u, p) = (ui.clone(), proxy.clone());
    glib::spawn_future_local(async move {
        let Ok(mut s) = p.receive_config_created().await else { return };
        while s.next().await.is_some() {
            load_configs(&u, None);
        }
    });

    let (u, p) = (ui.clone(), proxy.clone());
    glib::spawn_future_local(async move {
        let Ok(mut s) = p.receive_config_modified().await else { return };
        while let Some(sig) = s.next().await {
            if let Ok(a) = sig.args() {
                schedule_sidebar_refresh(&u, a.config());
            }
        }
    });

    let (u, p) = (ui.clone(), proxy.clone());
    glib::spawn_future_local(async move {
        let Ok(mut s) = p.receive_config_deleted().await else { return };
        while let Some(sig) = s.next().await {
            if let Ok(a) = sig.args() {
                if u.current_config().as_deref() == Some(a.config().as_str()) {
                    u.config.replace(None);
                }
            }
            load_configs(&u, None);
        }
    });

    let (u, p) = (ui.clone(), proxy.clone());
    glib::spawn_future_local(async move {
        let Ok(mut s) = p.receive_snapshot_created().await else { return };
        while let Some(sig) = s.next().await {
            if let Ok(a) = sig.args() {
                on_change(&u, a.config());
            }
        }
    });

    let (u, p) = (ui.clone(), proxy.clone());
    glib::spawn_future_local(async move {
        let Ok(mut s) = p.receive_snapshot_modified().await else { return };
        while let Some(sig) = s.next().await {
            if let Ok(a) = sig.args() {
                on_change(&u, a.config());
            }
        }
    });

    let (u, p) = (ui.clone(), proxy.clone());
    glib::spawn_future_local(async move {
        let Ok(mut s) = p.receive_snapshots_deleted().await else { return };
        while let Some(sig) = s.next().await {
            if let Ok(a) = sig.args() {
                on_change(&u, a.config());
            }
        }
    });
}

pub(crate) fn reload(ui: &Rc<Ui>) {
    let (Some(proxy), Some(cfg)) = (ui.proxy(), ui.current_config()) else { return };

    let generation = ui.generation.get() + 1;
    ui.generation.set(generation);
    if ui.snap_list.first_child().is_none() {
        ui.show_loading();
    }

    let ui = ui.clone();
    let mine = sidebar_read(&ui, &cfg);
    glib::spawn_future_local(async move {
        let started = std::time::Instant::now();
        let subvolume = ui.subvolume(&cfg).unwrap_or_default();
        let res = snapper::list(&proxy, &cfg, &subvolume).await;
        glib::g_debug!("snapper-gtk", "ListSnapshots: {:?}", started.elapsed());
        if ui.generation.get() != generation {
            return;
        }
        if res.as_ref().is_err_and(snapper::is_changed) {
            return load_configs(&ui, Some(cfg)); // that name is of another one now
        }
        let timeline = ui.configs.borrow().iter().find(|c| c.name == cfg)
            .and_then(|c| c.attrs.get("TIMELINE_CREATE")).map(|v| v == "yes");
        if is_last_read(&ui, &cfg, mine) {
            let count = res.as_ref().map(|s| s.iter().filter(|s| s.number != 0).count()).map_err(Clone::clone);
            update_sidebar(&ui, &cfg, &count, timeline);
        }
        match res {
            Ok(snaps) => {
                // A deleted one may have given its number to another
                let now: std::collections::HashMap<u32, &Snapshot> = snaps.iter().map(|s| (s.number, s)).collect();
                ui.selected.borrow_mut().retain(|_, (pre, post)| {
                    std::iter::once(&*pre).chain(post.iter()).all(|s| now.get(&s.number).is_some_and(|now| now.is_same(s)))
                });
                update_selection(&ui);
                fill_snapshots(&ui, &cfg, snaps, generation).await;
                if ui.generation.get() != generation {
                    return; // the read that replaced this one opens what was asked for
                }
                let wanted = ui.wanted.take().filter(|(config, number)| *config == cfg && *number != 0);
                let wanted = wanted.map(|(_, number)| {
                    ui.listed_snapshots.borrow().as_ref().and_then(|(_, snaps)| with_its_pair(snaps, number))
                });
                match wanted {
                    Some(Some((pre, post))) => push_detail(&ui, &cfg, &pre, &post),
                    Some(None) => ui.toast(crate::i18n::tr("Could not read the snapshot")),
                    None => {}
                }
            }
            Err(e) => {
                ui.wanted.take();
                ui.snap_list.remove_all();
                ui.list_rows.borrow_mut().clear();
                ui.listed_snapshots.replace(None);
                clear_selection(&ui);
                ui.show_error(crate::i18n::tr("Could not read snapshots"), &e);
            }
        }
    });
}

/// Shows a configuration and, if `number` is not 0, one of its snapshots.
pub(crate) fn open_from_outside(ui: &Rc<Ui>, config: String, number: u32) {
    ui.wanted.replace(Some((config.clone(), number)));
    ui.split.set_show_content(true);
    if ui.configs.borrow().is_empty() && loading(ui) {
        return; // still being read: see `connect`
    }
    if ui.current_config().as_ref() == Some(&config) {
        if number == 0 {
            ui.close_detail();
        }
        reload(ui);
    } else if ui.configs.borrow().iter().any(|c| c.name == config) {
        apply_hidden(ui, Some(config));
    } else {
        load_configs(ui, Some(config)); // perhaps it is new
    }
}

pub(crate) fn loading(ui: &Ui) -> bool {
    ui.stack.visible_child_name().is_none_or(|child| child == "loading")
}

/// Opens the dialog of an action of the launcher, once it is known which configuration is open.
pub(crate) fn when_loaded(ui: &Rc<Ui>, name: String) {
    if !LAUNCHER_ACTIONS.contains(&name.as_str()) {
        glib::g_warning!("snapper-gtk", "Unknown action: {name}");
        return;
    }
    let open = move |ui: &Ui| {
        // Not over another dialog, which could have something unsaved
        if ui.window.visible_dialog().is_none() {
            let _ = gtk::prelude::WidgetExt::activate_action(&ui.window, &format!("win.{name}"), None);
        }
    };
    if !loading(ui) {
        return open(ui);
    }
    let handler: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::default();
    let (weak, own) = (Rc::downgrade(ui), handler.clone());
    let id = ui.stack.connect_visible_child_name_notify(move |stack| {
        let Some(ui) = weak.upgrade().filter(|ui| !loading(ui)) else { return };
        if let Some(id) = own.take() {
            stack.disconnect(id);
            open(&ui);
        }
    });
    handler.replace(Some(id));
}

/// Those of data/*.desktop: actions of the window that open a dialog.
pub(crate) const LAUNCHER_ACTIONS: [&str; 3] = ["new-snapshot", "routines", "new-config"];

/// F5: reads the configurations again and, if they are the same, updates
/// the panel in place (snapshot count, permissions, timeline) and the
/// snapshot list of the open one, without losing the selection. If they
/// changed (created or deleted elsewhere), the panel is rebuilt.
pub(crate) fn reload_all(ui: &Rc<Ui>) {
    let Some(proxy) = ui.proxy() else { return };
    let mine = next_generation(&ui.configs_generation);
    let ui = ui.clone();
    glib::spawn_future_local(async move {
        let res = proxy.list_configs().await;
        if ui.configs_generation.get() != mine {
            return; // another read was already requested
        }
        let mut configs = match res {
            Ok(c) => c,
            Err(e) => return ui.toast(&snapper::describe_error(&e)),
        };
        configs.sort_by(|a, b| (a.name != "root", &a.name).cmp(&(b.name != "root", &b.name)));
        if !same_configs(&ui.configs.borrow(), &configs) {
            return load_configs(&ui, None);
        }
        crate::admin::set_roots(&configs);
        ui.configs.replace(configs.clone());
        for c in &configs {
            if ui.current_config().as_deref() != Some(c.name.as_str()) {
                refresh_sidebar_row(&ui, &c.name);
            }
        }
        reload(&ui);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_launcher_only_has_known_actions() {
        let launcher = include_str!("../data/io.github.jsunyermias.Checkpoints.desktop");
        let asked: Vec<_> = launcher.lines().filter_map(|l| l.strip_prefix("Exec=snapper-gtk --action=")).collect();
        assert_eq!(asked, super::LAUNCHER_ACTIONS);
        assert!(launcher.contains(&format!("\nActions={};\n", asked.join(";"))));
    }

    #[test]
    fn only_the_last_config_read_applies() {
        let c = Cell::new(0);
        let first = next_generation(&c);
        let second = next_generation(&c);
        // The first one arrives late: it is no longer the current one
        assert_ne!(c.get(), first);
        assert_eq!(c.get(), second);
    }
}
