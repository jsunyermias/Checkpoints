use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use futures_util::StreamExt;
use gtk::{gio, glib};

use crate::browser::push_detail;
use crate::settings;
use crate::snapper::{self, Config, Snapshot, SnapperProxy};

#[path = "sidebar.rs"]
mod sidebar;
#[allow(unused_imports)]
pub(crate) use sidebar::*;
#[path = "snapshots.rs"]
mod snapshots;
#[allow(unused_imports)]
pub(crate) use snapshots::*;
#[path = "dialogs.rs"]
mod dialogs;
#[allow(unused_imports)]
pub(crate) use dialogs::*;

pub struct Ui {
    pub(crate) window: adw::ApplicationWindow,
    /// Operations indicator (bottom-left corner)
    pub(crate) ops: Rc<crate::ops::Ops>,
    /// Where the indicator goes: in the sidebar or, with the window collapsed
    /// (the sidebar is hidden), over the whole window.
    sidebar_overlay: gtk::Overlay,
    window_overlay: gtk::Overlay,
    toasts: adw::ToastOverlay,
    pub(crate) split: adw::NavigationSplitView,
    config_list: gtk::ListBox,
    pub(crate) content_nav: adw::NavigationView,
    pub(crate) snap_page: adw::NavigationPage,
    snap_list: gtk::ListBox,
    stack: gtk::Stack,
    status: adw::StatusPage,
    new_btn: gtk::Button,
    settings_action: gio::SimpleAction,

    // ── Multiple snapshot selection ──
    snap_view: adw::ToolbarView,
    sel_label: gtk::Label,
    sel_delete: gtk::Button,
    sel_multicompare: gtk::Button,
    sel_cleanup: gtk::MenuButton,
    /// Key: snapshot number (the “pre” in pairs)
    selected: RefCell<std::collections::BTreeMap<u32, (Snapshot, Option<Snapshot>)>>,
    /// Configuration the selection belongs to (the numbers are only valid there)
    selected_cfg: RefCell<Option<String>>,
    pub(crate) listed_snapshots: RefCell<Option<(String, Vec<Snapshot>)>>,
    /// Configurations with a destructive operation running (one at a time)
    busy_configs: RefCell<std::collections::HashSet<String>>,
    /// Sidebar rows, by configuration name
    sidebar_rows: RefCell<HashMap<String, SidebarRow>>,
    /// Whether the user can use each configuration (according to snapperd)
    config_access: RefCell<HashMap<String, bool>>,
    /// Configurations with a refresh of their row already scheduled
    row_refresh_pending: RefCell<std::collections::HashSet<String>>,
    /// Pending reload (to group consecutive snapperd signals)
    reload_pending: Cell<bool>,
    sel_all: gtk::Button,
    checks: RefCell<Vec<(u32, gtk::CheckButton)>>,

    proxy: RefCell<Option<SnapperProxy<'static>>>,
    pub(crate) configs: RefCell<Vec<Config>>,
    config: RefCell<Option<String>>,
    /// Discards responses from old loads.
    generation: Cell<u64>,
    /// Configuration read in progress (at startup, F5, notifications): only the
    /// latest one is applied; an earlier response that arrives late is discarded.
    configs_generation: Cell<u64>,
}

impl Ui {
    pub(crate) fn toast(&self, msg: &str) {
        self.toasts.add_toast(adw::Toast::new(crate::privileged::display_error(msg)));
    }

    fn show_loading(&self) {
        self.stack.set_visible_child_name("loading");
    }

    fn show_status(&self, icon: &str, title: &str, description: &str) {
        self.status.set_icon_name(Some(icon));
        self.status.set_title(title);
        self.status.set_description(Some(&glib::markup_escape_text(description)));
        if let Some(retry) = self.status.child() {
            retry.set_visible(false);
        }
        self.stack.set_visible_child_name("status");
    }

    fn show_error(&self, title: &str, e: &zbus::Error) {
        self.show_status("dialog-error-symbolic", title, &snapper::describe_error(e));
        if let Some(retry) = self.status.child() {
            retry.set_visible(true);
        }
    }

    pub(crate) fn proxy(&self) -> Option<SnapperProxy<'static>> {
        self.proxy.borrow().clone()
    }

    pub(crate) fn current_config(&self) -> Option<String> {
        self.config.borrow().clone()
    }
}

/// Reservation of a configuration for a destructive operation (restore,
/// rollback, deleting snapshots or the configuration). It is released when
/// dropped (also if the operation ends with an error or a `return`).
pub(crate) struct ConfigLock {
    ui: Rc<Ui>,
    cfg: String,
}

impl Drop for ConfigLock {
    fn drop(&mut self) {
        self.ui.busy_configs.borrow_mut().remove(&self.cfg);
        show_busy(&self.ui, &self.cfg);
    }
}

/// `None` (and a warning) if another operation is already running on that configuration.
pub(crate) fn lock_config(ui: &Rc<Ui>, cfg: &str) -> Option<ConfigLock> {
    if ui.busy_configs.borrow_mut().insert(cfg.to_string()) {
        show_busy(ui, cfg);
        Some(ConfigLock { ui: ui.clone(), cfg: cfg.to_string() })
    } else {
        ui.toast(&crate::trf!("An operation is already in progress in “{cfg}”; wait for it to finish", cfg = cfg));
        None
    }
}

// When the panel collapses there are two navigation stacks. Each header
// goes back to its own level without relying on the inherited action.
pub(crate) fn back_button(header: &adw::HeaderBar, back: impl Fn() + 'static) -> gtk::Button {
    header.set_show_back_button(false);
    let button = gtk::Button::builder()
        .icon_name("go-previous-symbolic")
        .tooltip_text(crate::i18n::tr("Back"))
        .build();
    button.connect_clicked(move |_| back());
    header.pack_start(&button);
    button
}

pub fn build(app: &adw::Application) {
    // ── Sidebar: configurations ─────────────────────────────────────
    let config_list = gtk::ListBox::new();
    config_list.add_css_class("navigation-sidebar");

    let sidebar_view = adw::ToolbarView::new();
    let menu = gio::Menu::new();
    menu.append(Some(crate::i18n::tr("New configuration…")), Some("win.new-config"));
    menu.append(Some(crate::i18n::tr("Automatic routines")), Some("win.routines"));
    // Only what does not depend on the open configuration: its actions are in
    // the ⋮ menu of the snapshot list, whose header shows its name
    let about_section = gio::Menu::new();
    about_section.append_submenu(Some(crate::i18n::tr("Appearance")), &crate::appearance::menu());
    about_section.append_submenu(Some(crate::i18n::tr("Language")), &crate::i18n::language_menu());
    about_section.append(Some(crate::i18n::tr("Keyboard shortcuts")), Some("win.shortcuts"));
    about_section.append(Some(crate::i18n::tr("About Checkpoints")), Some("win.about"));
    menu.append_section(None, &about_section);
    let main_menu = crate::menu::popover(&menu);
    crate::menu::limit_submenu(&main_menu, crate::i18n::tr("Language"), 13);
    let menu_btn = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text(crate::i18n::tr("Main menu"))
        .popover(&main_menu)
        .primary(true)
        .build();
    let sidebar_header = adw::HeaderBar::new();
    // Main menu on the right of the panel
    sidebar_header.pack_end(&menu_btn);
    sidebar_view.add_top_bar(&sidebar_header);
    // The operations indicator goes over the sidebar (without overflowing it)
    let sidebar_overlay = gtk::Overlay::new();
    sidebar_overlay.set_child(Some(
        &gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&config_list)
            .build(),
    ));
    sidebar_view.set_content(Some(&sidebar_overlay));
    let sidebar_page = adw::NavigationPage::new(&sidebar_view, crate::app_name());

    // ── Content: snapshot list ──────────────────────────────────────
    let new_btn = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text(crate::i18n::tr("New snapshot"))
        .sensitive(false)
        .css_classes(["flat"])
        .valign(gtk::Align::Center)
        .build();
    // Settings of the open configuration: in the main menu (and Ctrl+,)
    let settings_action = gio::SimpleAction::new("config-settings", None);
    settings_action.set_enabled(false);

    let header = adw::HeaderBar::new();
    // Settings of the open configuration (disabled with its action when none is open)
    let settings_btn = gtk::Button::builder()
        .icon_name("org.gnome.Settings-symbolic")
        .tooltip_text(crate::i18n::tr("Configuration settings…").trim_end_matches(['…', '.']))
        .action_name("win.config-settings")
        .build();

    let snap_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .valign(gtk::Align::Start)
        .css_classes(["boxed-list"])
        .build();

    // Heading above the list (outside its scroll, so it stays visible), so it is
    // clear what the rows are, with “New snapshot” beside it and “Clean up now” for this configuration on the right
    let snap_heading = gtk::Label::builder()
        .label(crate::i18n::tr("Snapshots"))
        .xalign(0.0)
        .css_classes(["heading"])
        .build();
    let cleanup_now_btn = gtk::MenuButton::builder()
        .child(&adw::ButtonContent::builder()
            .icon_name("user-trash-symbolic")
            .label(crate::i18n::tr("Clean up now"))
            .build())
        .menu_model(&cleanup_now_items("win"))
        .css_classes(["flat"])
        .hexpand(true)
        .halign(gtk::Align::End)
        .build();
    settings_action.bind_property("enabled", &cleanup_now_btn, "sensitive").sync_create().build();
    let heading_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    heading_row.append(&snap_heading);
    heading_row.append(&new_btn);
    heading_row.append(&cleanup_now_btn);
    // Same width and side margins as the list, so the button lines up with its rows
    let clamp = |child: &gtk::Widget, top: i32, bottom: i32| {
        adw::Clamp::builder()
            .maximum_size(800)
            .margin_top(top)
            .margin_bottom(bottom)
            .margin_start(12)
            .margin_end(12)
            .child(child)
            .build()
    };
    let list_scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&clamp(snap_list.upcast_ref(), 0, 18))
        .build();
    let list_page = gtk::Box::new(gtk::Orientation::Vertical, 0);
    list_page.append(&clamp(heading_row.upcast_ref(), 12, 6));
    list_page.append(&list_scroller);

    let spinner = gtk::Spinner::builder()
        .spinning(true)
        .width_request(32)
        .height_request(32)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .build();

    let status = adw::StatusPage::new();
    let retry = gtk::Button::builder()
        .label(crate::i18n::tr("Retry"))
        .action_name("win.refresh")
        .halign(gtk::Align::Center)
        .css_classes(["pill"])
        .build();
    status.set_child(Some(&retry));

    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .build();
    stack.add_named(&spinner, Some("loading"));
    stack.add_named(&status, Some("status"));
    stack.add_named(&list_page, Some("list"));

    // Bottom bar of the selection mode
    // Compact so that it fits in narrow windows (the bar counts towards the
    // minimum window width even when hidden).
    let sel_label = gtk::Label::builder()
        .label(crate::i18n::tr("None selected"))
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .xalign(0.0)
        .build();
    let sel_all = gtk::Button::builder()
        .icon_name("edit-select-all-symbolic")
        .tooltip_text(crate::i18n::tr("Select all"))
        .build();
    let sel_delete = gtk::Button::builder()
        .label(crate::i18n::tr("Delete"))
        .sensitive(false)
        .css_classes(["destructive-action"])
        .build();
    let cleanup_menu = gio::Menu::new();
    let cleanup_section = gio::Menu::new();
    for (value, _, label, _) in snapper::CLEANUP_ALGORITHMS {
        let label = crate::i18n::tr(label);
        let label = if *value == "empty-pre-post" { crate::trf!("{label} (pairs only)", label = label) } else { label.to_string() };
        let item = gio::MenuItem::new(Some(&label), None);
        item.set_action_and_target_value(Some("sel.cleanup"), Some(&value.to_variant()));
        cleanup_section.append_item(&item);
    }
    cleanup_menu.append_section(Some(crate::i18n::tr("Automatic cleanup")), &cleanup_section);
    let sel_cleanup = gtk::MenuButton::builder()
        .label(crate::i18n::tr("Cleanup"))
        .menu_model(&cleanup_menu)
        .direction(gtk::ArrowType::Up)
        .sensitive(false)
        .build();

    let sel_clear = gtk::Button::builder()
        .icon_name("edit-clear-all-symbolic")
        .tooltip_text(crate::i18n::tr("Deselect"))
        .build();
    let sel_multicompare = gtk::Button::with_label(crate::i18n::tr("Multi-Comparison"));
    let sel_bar = gtk::ActionBar::new();
    // [count] … [select all] [deselect] [cleanup] [delete]
    sel_bar.pack_start(&sel_label);
    sel_bar.pack_end(&sel_delete);
    sel_bar.pack_end(&sel_cleanup);
    sel_bar.pack_end(&sel_multicompare);
    sel_bar.pack_end(&sel_clear);
    sel_bar.pack_end(&sel_all);

    let snap_view = adw::ToolbarView::new();
    snap_view.add_top_bar(&header);
    snap_view.add_bottom_bar(&sel_bar);
    snap_view.set_reveal_bottom_bars(false);
    snap_view.set_content(Some(&stack));
    let snap_page = adw::NavigationPage::new(&snap_view, crate::i18n::tr("Snapshots"));

    let content_nav = adw::NavigationView::new();
    content_nav.add(&snap_page);
    let content_page = adw::NavigationPage::new(&content_nav, crate::i18n::tr("Snapshots"));

    let split = adw::NavigationSplitView::new();
    let weak_split = split.downgrade();
    let back = back_button(&header, move || {
        if let Some(split) = weak_split.upgrade() {
            split.set_show_content(false);
        }
    });
    split.bind_property("collapsed", &back, "visible").sync_create().build();
    header.pack_start(&settings_btn);
    split.set_sidebar(Some(&sidebar_page));
    split.set_content(Some(&content_page));

    let ops = crate::ops::Ops::new();
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&split));
    sidebar_overlay.add_overlay(ops.widget());
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&overlay));

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(crate::app_name())
        .default_width(960)
        .default_height(640)
        .width_request(360)
        .height_request(294)
        .content(&toasts)
        .build();
    // The other applications of the project, before the section of this one
    if let Some(related) = crate::related::install(&window, crate::APP_ID) {
        menu.insert_section(2, None, &related);
    }

    let bp = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        600.0,
        adw::LengthUnit::Sp,
    ));
    bp.add_setter(&split, "collapsed", Some(&true.to_value()));
    window.add_breakpoint(bp);

    let ui = Rc::new(Ui {
        window,
        ops,
        sidebar_overlay,
        window_overlay: overlay,
        toasts,
        split,
        config_list,
        content_nav,
        snap_page,
        snap_list,
        stack,
        status,
        new_btn,
        settings_action,
        snap_view,
        sel_label,
        sel_delete,
        sel_multicompare,
        sel_cleanup,
        selected: RefCell::default(),
        selected_cfg: RefCell::default(),
        listed_snapshots: RefCell::default(),
        busy_configs: RefCell::default(),
        sidebar_rows: RefCell::default(),
        config_access: RefCell::default(),
        row_refresh_pending: RefCell::default(),
        reload_pending: Cell::new(false),
        sel_all: sel_all.clone(),
        checks: RefCell::default(),
        proxy: RefCell::new(None),
        configs: RefCell::new(Vec::new()),
        config: RefCell::new(None),
        generation: Cell::new(0),
        configs_generation: Cell::new(0),
    });

    // ── Widget signals ──────────────────────────────────────────────
    {
        let ui2 = ui.clone();
        ui.config_list.connect_row_selected(move |_, row| {
            mark_current(&ui2);
            let Some(row) = row else { return };
            let name = ui2
                .configs
                .borrow()
                .get(row.index() as usize)
                .map(|c| c.name.clone());
            if let Some(name) = name {
                ui2.snap_page.set_title(&name);
                ui2.config.replace(Some(name));
                ui2.new_btn.set_sensitive(true);
                ui2.settings_action.set_enabled(true);
                // The list of the previous configuration disappears right away: that way
                // nothing from it can be selected (or deleted) with the new one active.
                clear_selection(&ui2);
                ui2.snap_list.remove_all();
                ui2.checks.borrow_mut().clear();
                ui2.show_loading();
                ui2.content_nav.pop_to_page(&ui2.snap_page);
                reload(&ui2);
            }
        });
    }
    {
        let ui2 = ui.clone();
        ui.config_list
            .connect_row_activated(move |_, _| ui2.split.set_show_content(true));
    }
    {
        let ui2 = ui.clone();
        ui.new_btn.connect_clicked(move |_| create_dialog(&ui2));
    }
    {
        let ui2 = ui.clone();
        ui.settings_action.connect_activate(move |_, _| protected_dialog(&ui2, settings::config_dialog));
        ui.window.add_action(&ui.settings_action);
    }
    add_actions(&ui);
    {
        let weak = Rc::downgrade(&ui);
        ui.sel_multicompare.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() { multicompare_selected(&ui); }
        });
    }
    // Resizing does not need to query Snapper again.
    {
        let ui2 = ui.clone();
        ui.split.connect_collapsed_notify(move |_| {
            place_ops_indicator(&ui2);
            mark_current(&ui2);
        });
    }
    {
        let ui2 = ui.clone();
        sel_clear.connect_clicked(move |_| clear_selection(&ui2));
    }
    {
        let ui2 = ui.clone();
        sel_all.connect_clicked(move |_| {
            for (_, c) in ui2.checks.borrow().iter() {
                c.set_active(true);
            }
        });
    }
    {
        let ui2 = ui.clone();
        ui.sel_delete.connect_clicked(move |_| delete_selected(&ui2));
    }
    {
        let group = gio::SimpleActionGroup::new();
        let action = gio::SimpleAction::new("cleanup", Some(glib::VariantTy::STRING));
        let ui2 = ui.clone();
        action.connect_activate(move |_, value| {
            if let Some(value) = value.and_then(|v| v.get::<String>()) {
                cleanup_selected(&ui2, value);
            }
        });
        group.add_action(&action);
        ui.sel_cleanup.insert_action_group("sel", Some(&group));
    }

    restore_window_state(&ui.window);
    {
        let ui2 = ui.clone();
        let confirmed = Rc::new(Cell::new(false));
        ui.window.connect_close_request(move |w| {
            save_window_state(w);
            // Warn if restores or deletions are running
            if ui2.busy_configs.borrow().is_empty() || confirmed.get() {
                return glib::Propagation::Proceed;
            }
            // If the application exited now, snapper (its child) would have nobody
            // to write its progress to and could die halfway. That is why only the
            // window is hidden and the application keeps running until everything finishes.
            let dialog = adw::AlertDialog::new(
                Some(crate::i18n::tr("Operations are in progress")),
                Some(crate::i18n::tr("If you close now, the window will be hidden and the application will continue running in the background until the operations finish. You will not see progress or warnings.")),
            );
            dialog.add_responses(&[("cancel", crate::i18n::tr("_Stay here")), ("close", crate::i18n::tr("_Close when finished"))]);
            dialog.set_default_response(Some("cancel"));
            dialog.set_close_response("cancel");
            let (w, confirmed, ui3) = (w.clone(), confirmed.clone(), ui2.clone());
            glib::spawn_future_local(async move {
                if dialog.choose_future(Some(&w)).await != "close" {
                    return;
                }
                let hold = w.application().map(|app| app.hold());
                w.set_visible(false);
                while !ui3.busy_configs.borrow().is_empty() {
                    glib::timeout_future(std::time::Duration::from_millis(500)).await;
                }
                confirmed.set(true);
                w.close();
                drop(hold);
            });
            glib::Propagation::Stop
        });
    }

    ui.window.present();
    connect(&ui);
}

fn connect(ui: &Rc<Ui>) {
    let ui = ui.clone();
    glib::spawn_future_local(async move {
        ui.show_loading();

        let proxy = match snapper::connect().await {
            Ok(p) => p,
            Err(e) => return ui.show_error(crate::i18n::tr("Could not connect to snapperd"), &e),
        };
        ui.proxy.replace(Some(proxy.clone()));
        watch_signals(&ui, &proxy);

        load_configs(&ui, None);
    });
}

/// (Re)loads the sidebar and selects `select`, the current one or the first.
/// Starts a configuration read: makes previous ones obsolete.
fn next_generation(c: &Cell<u64>) -> u64 {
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
            ui.config_list.append(&row.row);
            ui.sidebar_rows.borrow_mut().insert(c.name.clone(), row);
            show_busy(&ui, &c.name);
        }

        if configs.is_empty() {
            ui.config.replace(None);
            // Whatever snapshots were being read have nowhere to go,
            // and neither has the selection (nor its action bar)
            next_generation(&ui.generation);
            clear_selection(&ui);
            ui.new_btn.set_sensitive(false);
            ui.settings_action.set_enabled(false);
            ui.snap_list.remove_all();
            ui.snap_page.set_title(crate::app_name());
            ui.content_nav.pop_to_page(&ui.snap_page);
            ui.show_status(
                "drive-harddisk-symbolic",
                crate::i18n::tr("No configurations"),
                crate::i18n::tr("Create one from the main menu → “New configuration…”"),
            );
        } else {
            let idx = select
                .and_then(|n| configs.iter().position(|c| c.name == n))
                .unwrap_or(0);
            ui.config_list
                .select_row(ui.config_list.row_at_index(idx as i32).as_ref());
            for c in &configs {
                if c.name != configs[idx].name {
                    refresh_sidebar_row(&ui, &c.name);
                }
            }
        }
    });
}

/// Reloads the list when snapperd reports changes in the open configuration.
fn watch_signals(ui: &Rc<Ui>, proxy: &SnapperProxy<'static>) {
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
    glib::spawn_future_local(async move {
        let started = std::time::Instant::now();
        let res = proxy.list_snapshots(&cfg).await;
        glib::g_debug!("snapper-gtk", "ListSnapshots: {:?}", started.elapsed());
        if ui.generation.get() != generation {
            return;
        }
        let timeline = ui.configs.borrow().iter().find(|c| c.name == cfg)
            .and_then(|c| c.attrs.get("TIMELINE_CREATE")).map(|v| v == "yes");
        update_sidebar(&ui, &cfg, &res, timeline);
        match res {
            Ok(snaps) => fill_snapshots(&ui, &cfg, snaps, generation).await,
            Err(e) => {
                ui.snap_list.remove_all();
                ui.show_error(crate::i18n::tr("Could not read snapshots"), &e);
            }
        }
    });
}

/// Are they the same configurations (name and subvolume, in the same order)?
fn same_configs(old: &[snapper::Config], new: &[snapper::Config]) -> bool {
    old.len() == new.len() && old.iter().zip(new).all(|(a, b)| a.name == b.name && a.subvolume == b.subvolume)
}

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

/// Context menu on right click (or long press on touch screens).
/// Menu actions are looked up from `widget` upwards.
pub(crate) fn attach_context_menu(widget: &impl IsA<gtk::Widget>, menu: &gio::Menu) {
    let show = {
        let (widget, menu) = (widget.clone().upcast::<gtk::Widget>(), menu.clone());
        move |x: f64, y: f64| {
            let popover = crate::menu::popover(&menu);
            popover.set_parent(&widget);
            popover.set_has_arrow(false);
            popover.set_halign(gtk::Align::Start);
            popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
            popover.connect_closed(|p| {
                let p = p.clone();
                glib::idle_add_local_once(move || p.unparent());
            });
            popover.popup();
        }
    };
    let click = gtk::GestureClick::builder().button(gtk::gdk::BUTTON_SECONDARY).build();
    {
        let show = show.clone();
        click.connect_pressed(move |g, _, x, y| {
            g.set_state(gtk::EventSequenceState::Claimed);
            show(x, y);
        });
    }
    widget.add_controller(click);
    let long = gtk::GestureLongPress::builder().touch_only(true).build();
    long.connect_pressed(move |g, x, y| {
        g.set_state(gtk::EventSequenceState::Claimed);
        show(x, y);
    });
    widget.add_controller(long);
}

pub(crate) fn info_row(title: &str, value: &str) -> adw::ActionRow {
    adw::ActionRow::builder()
        .title(title)
        .subtitle(value)
        .use_markup(false)
        .subtitle_selectable(true)
        .css_classes(["property"])
        .build()
}

/// Text row for the user data, in snapper's format
/// (`key=value, key=value`). It is marked red while invalid.
pub(crate) fn userdata_row(initial: &str) -> adw::EntryRow {
    let row = adw::EntryRow::builder()
        .title(crate::i18n::tr("User data (key=value, …)"))
        .text(initial)
        .build();
    row.connect_changed(|r| {
        if snapper::parse_userdata(&r.text()).is_ok() {
            r.remove_css_class("error");
        } else {
            r.add_css_class("error");
        }
    });
    row
}

fn add_actions(ui: &Rc<Ui>) {
    crate::appearance::install(&ui.window, &ui.toasts);
    crate::i18n::install_action(&ui.window, &ui.toasts);
    let action = |name: &str, f: fn(&Rc<Ui>)| {
        let a = gio::SimpleAction::new(name, None);
        let ui2 = ui.clone();
        a.connect_activate(move |_, _| f(&ui2));
        ui.window.add_action(&a);
    };
    action("new-config", |ui| protected_dialog(ui, settings::new_config_dialog));
    action("routines", |ui| protected_dialog(ui, settings::routines_dialog));
    action("about", about);
    // F5: everything that is shown. If snapperd was not available at
    // startup, it is tried again
    action("refresh", |ui| {
        if ui.proxy().is_none() {
            connect(ui);
        } else {
            reload_all(ui);
        }
    });
    action("new-snapshot", |ui| {
        if ui.new_btn.is_sensitive() {
            create_dialog(ui);
        }
    });
    {
        let a = gio::SimpleAction::new("cleanup-now", Some(glib::VariantTy::STRING));
        let ui2 = ui.clone();
        a.connect_activate(move |_, v| {
            if let (Some(cfg), Some(algo)) = (ui2.current_config(), v.and_then(|v| v.get::<String>())) {
                confirm_cleanup_now(&ui2, &cfg, &algo);
            }
        });
        ui.window.add_action(&a);
    }

    action("shortcuts", shortcuts_dialog);
}

#[cfg(test)]
mod tests {

    #[test]
    fn sidebar_shows_the_configured_filesystem_without_guessing() {
        let mut c = Config { name: "home".into(), subvolume: "/home".into(), attrs: Default::default() };
        assert_eq!(sidebar_summary(&c, "…"), "…");
        c.attrs.insert("FSTYPE".into(), "btrfs".into());
        assert_eq!(sidebar_summary(&c, "3 snapshots"), "btrfs · 3 snapshots");
        c.attrs.insert("FSTYPE".into(), "lvm(xfs)".into());
        assert_eq!(sidebar_summary(&c, "No permission"), "lvm(xfs) · No permission");
    }

    #[test]
    fn snapshot_menu_order() {
        let menu = snapshot_context_menu();
        assert_eq!(menu.n_items(), 2);
        let section = |i| menu.item_link(i, "section").unwrap();
        let values = |model: gio::MenuModel, attr: &str| {
            (0..model.n_items()).map(|i| {
                model.item_attribute_value(i, attr, None).unwrap().get::<String>().unwrap()
            }).collect::<Vec<_>>()
        };
        assert_eq!(values(section(0), "action"), ["snap.open", "snap.multicompare", "snap.edit", "snap.delete"]);
        for (i, action) in [(1, "snap.multicompare"), (2, "snap.edit"), (3, "snap.delete")] {
            let slot = section(0).item_attribute_value(i, "custom", None).unwrap();
            assert_eq!(slot.str(), Some(action));
        }
        assert_eq!(values(section(1), "action"), ["snap.explore"]);
        assert_eq!(values(section(1), "custom"), ["snap.explore"]);
        assert_eq!(cleanup_options(true).n_items(), 4);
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

    #[test]
    fn f5_rebuilds_the_panel_only_if_configs_changed() {
        let c = |n: &str, sub: &str| snapper::Config { name: n.into(), subvolume: sub.into(), attrs: Default::default() };
        let a = vec![c("root", "/"), c("home", "/home")];
        assert!(same_configs(&a, &[c("root", "/"), c("home", "/home")]));
        assert!(!same_configs(&a, &[c("root", "/")]));
        assert!(!same_configs(&a, &[c("root", "/"), c("data", "/srv")]));
        assert!(!same_configs(&a, &[c("root", "/"), c("home", "/other")]));
    }

    use super::*;

    #[test]
    fn mounted_snapshot_detection() {
        let info = b"36 25 0:32 / / rw - btrfs /dev/sda2 rw\n\
90 36 253:3 / /srv/my\\040data/.snapshots/5/snapshot ro - ext4 /dev/vg/snap5 ro\n\
91 36 253:4 / /srv/my\\040data/.snapshots/7/other ro - ext4 /dev/vg/x ro\n\
92 36 253:5 / /srv/my\\040data/.snapshots/x/snapshot ro - ext4 /dev/vg/y ro\n";
        let mounts = parse_mount_points(info);
        assert!(mounts.contains(std::path::Path::new("/srv/my data/.snapshots/5/snapshot")));
        let found = snapshots_in("/srv/my data", &mounts);
        assert_eq!(found.into_iter().collect::<Vec<_>>(), vec![5]);
        assert!(snapshots_in("/", &mounts).is_empty());
    }
}
