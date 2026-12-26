//! Dialogs of the main window: create, delete, shortcuts and About.
use super::*;


pub(super) fn create_dialog(ui: &Rc<Ui>) {
    let (Some(proxy), Some(cfg)) = (ui.proxy(), ui.current_config()) else { return };
    let ui = ui.clone();
    glib::spawn_future_local(async move {
        // Pre without post, so that a pair can be closed
        let snaps = proxy.list_snapshots(&cfg).await.unwrap_or_default();
        let open_pres: Vec<Snapshot> = snaps
            .iter()
            .filter(|s| s.kind == 1 && !snaps.iter().any(|p| p.kind == 2 && p.pre_number == s.number))
            .cloned()
            .collect();

        let (single, pre_label, post_label) = (
            crate::i18n::tr("Single"),
            crate::i18n::trc("snapshot type", "Pre"),
            crate::i18n::trc("snapshot type", "Post"),
        );
        let kinds: &[&str] = if open_pres.is_empty() { &[single, pre_label] } else { &[single, pre_label, post_label] };
        let kind = adw::ComboRow::builder()
            .title(crate::i18n::tr("Type"))
            .model(&gtk::StringList::new(kinds))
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
            let (pre_row, read_only) = (pre_row.clone(), read_only.clone());
            kind.connect_selected_notify(move |k| {
                pre_row.set_visible(k.selected() == 2);
                read_only.set_visible(k.selected() == 0);
            });
        }

        let dialog = adw::AlertDialog::new(Some(crate::i18n::tr("New snapshot")), None);
        dialog.add_responses(&[("cancel", crate::i18n::tr("_Cancel")), ("create", crate::i18n::tr("_Create"))]);
        dialog.set_response_appearance("create", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("create"));
        dialog.set_close_response("cancel");
        dialog.set_extra_child(Some(&fields));
        {
            let d = dialog.clone();
            userdata.connect_changed(move |r| d.set_response_enabled("create", snapper::parse_userdata(&r.text()).is_ok()));
        }

        if dialog.choose_future(Some(&ui.window)).await != "create" {
            return;
        }
        let Ok(mut ud) = snapper::parse_userdata(&userdata.text()) else { return };
        if important.is_active() {
            ud.insert("important".into(), "yes".into());
        }
        let ud: HashMap<&str, &str> = ud.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let text = crate::changes::escape(desc.text().as_bytes());
        let algo = snapper::CLEANUP_ALGORITHMS[cleanup.selected() as usize].0;
        let res = match kind.selected() {
            1 => proxy.create_pre_snapshot(&cfg, &text, algo, ud).await,
            2 => {
                let pre = &open_pres[open_pres.len() - 1 - pre_row.selected() as usize];
                proxy.create_post_snapshot(&cfg, pre.number, &text, algo, ud).await
            }
            _ if read_only.is_active() => proxy.create_single_snapshot(&cfg, &text, algo, ud).await,
            _ => proxy.create_single_snapshot_v2(&cfg, 0, false, &text, algo, ud).await,
        };
        match res {
            Ok(n) => {
                ui.toast(&crate::trf!("Snapshot #{n} created", n = n));
                reload(&ui);
            }
            Err(e) if snapper::is_unknown_method(&e) => {
                ui.toast(crate::i18n::tr("This version of snapper does not support creating writable snapshots"))
            }
            Err(e) => ui.toast(&snapper::describe_error(&e)),
        }
    });
}

pub(crate) fn confirm_delete(ui: &Rc<Ui>, cfg: &str, pre: &Snapshot, post: &Option<Snapshot>) {
    let Some(proxy) = ui.proxy() else { return };
    let mut numbers = vec![pre.number];
    if let Some(p) = post {
        numbers.push(p.number);
    }
    let label = numbers_label(pre, post);

    let dialog = adw::AlertDialog::new(
        Some(crate::i18n::tr("Delete snapshot?")),
        Some(&crate::trf!("{label} will be permanently deleted.", label = label)),
    );
    dialog.add_responses(&[("cancel", crate::i18n::tr("_Cancel")), ("delete", crate::i18n::tr("_Delete"))]);
    dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");

    let (ui, cfg) = (ui.clone(), cfg.to_string());
    glib::spawn_future_local(async move {
        if dialog.choose_future(Some(&ui.window)).await != "delete" {
            return;
        }
        match delete_and_verify(&ui, &proxy, &cfg, &numbers).await {
            Ok(msg) => {
                ui.toast(&msg);
                ui.close_detail();
                reload(&ui);
            }
            Err(e) => ui.toast(&e),
        }
    });
}

/// Deletes and checks what was really deleted: snapper may refuse to
/// delete some (the one in use as the system, for example) without an error.
pub(super) async fn delete_and_verify(ui: &Rc<Ui>, proxy: &SnapperProxy<'static>, cfg: &str, numbers: &[u32]) -> Result<String, String> {
    let Some(_lock) = lock_config(ui, cfg) else {
        return Err(crate::i18n::tr("Operation cancelled").into());
    };
    let res = proxy.delete_snapshots(cfg, numbers).await;
    // Three cases: deleted, not deleted and not verifiable
    let remaining: Option<Vec<u32>> = proxy
        .list_snapshots(cfg)
        .await
        .ok()
        .map(|list| numbers.iter().copied().filter(|n| list.iter().any(|s| s.number == *n)).collect());
    res.map_err(|e| snapper::describe_error(&e))?;
    let Some(remaining) = remaining else {
        return Ok(crate::i18n::tr("Snapper accepted the deletion, but the result could not be verified; reload the list").into());
    };
    let deleted = numbers.len() - remaining.len();
    Ok(if remaining.is_empty() {
        crate::trnf!("{n} snapshot deleted", "{n} snapshots deleted", deleted, n = deleted)
    } else {
        let list: Vec<String> = remaining.iter().map(|n| format!("#{n}")).collect();
        crate::trf!("Deleted {deleted} of {arg0}; snapper did not delete {arg1} (they may be in use or protected)", deleted = deleted, arg0 = numbers.len(), arg1 = list.join(", "))
    })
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
    dialog.present(Some(&ui.window));
}
