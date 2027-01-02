use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use futures_util::StreamExt;
use gtk::{gio, glib};

use crate::detail::push_detail;
use crate::edit::delete_shown;
use crate::listing::*;
use crate::settings;
use crate::snapper::{self, Config, Snapshot, SnapperProxy};
use crate::widgets::*;

/// Minimum width of the window: that of the page of a snapshot, whose header has more buttons
/// than any other.
const MIN_WIDTH: i32 = 480;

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
#[path = "locks.rs"]
mod locks;
pub(crate) use locks::*;
#[path = "loading.rs"]
mod loading;
pub(crate) use loading::*;

#[path = "panes.rs"]
mod panes;
#[path = "tour.rs"]
mod tour;
#[path = "tray.rs"]
pub(crate) mod tray;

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
    /// The snapshot list and what is open from it: two columns when there is room
    pub(crate) columns: adw::NavigationSplitView,
    /// Root of `content_nav`, shown while no snapshot is open
    empty_page: adw::NavigationPage,
    /// The page being closed is only making way for another snapshot
    pub(crate) replacing_detail: Cell<bool>,
    /// Snapshot whose changes are open, to mark its row
    open_snapshot: Cell<Option<u32>>,
    snap_page: adw::NavigationPage,
    snap_list: gtk::ListBox,
    stack: gtk::Stack,
    status: adw::StatusPage,
    /// Under the status text: try again, or create the first snapshot
    retry_btn: gtk::Button,
    first_btn: gtk::Button,
    new_btn: gtk::Button,
    settings_action: gio::SimpleAction,

    // ── Multiple snapshot selection ──
    sel_count: gtk::Label,
    /// Key: snapshot number (the “pre” in pairs)
    selected: RefCell<std::collections::BTreeMap<u32, (Snapshot, Option<Snapshot>)>>,
    /// Configuration the selection belongs to (the numbers are only valid there)
    selected_cfg: RefCell<Option<String>>,
    pub(crate) listed_snapshots: RefCell<Option<(String, Vec<Snapshot>)>>,
    /// Configurations with a destructive operation running (one at a time)
    busy_configs: RefCell<std::collections::HashSet<String>>,
    /// Changes being saved without reserving a configuration (see `working`)
    working: Cell<u32>,
    /// One of them failed with the window hidden: it is shown again and stays
    keep_open: Cell<bool>,
    /// Sidebar rows, by configuration name
    sidebar_rows: RefCell<HashMap<String, SidebarRow>>,
    /// Whether the user can use each configuration (according to snapperd)
    config_access: RefCell<HashMap<String, bool>>,
    /// Configurations with a refresh of their row already scheduled
    row_refresh_pending: RefCell<std::collections::HashSet<String>>,
    /// Pending reload (to group consecutive snapperd signals)
    reload_pending: Cell<bool>,
    list_rows: RefCell<Vec<ListRow>>,
    /// Shows only the snapshots with this text in their description
    search_bar: gtk::SearchBar,
    search_entry: gtk::SearchEntry,
    /// Takes the place of the list when the search finds nothing
    not_found: adw::StatusPage,
    /// Configurations hidden from the sidebar, and whether they are shown anyway
    hidden_configs: RefCell<std::collections::BTreeSet<String>>,
    show_hidden: Cell<bool>,
    /// Section of the main menu that starts with the hidden subvolumes.
    hidden_menu: gio::Menu,
    /// What the system starts from, for the configuration in the list.
    boot: Cell<snapper::Boot>,
    /// Actions on the selected snapshots.
    selection_group: gio::SimpleActionGroup,

    proxy: RefCell<Option<SnapperProxy<'static>>>,
    pub(crate) configs: RefCell<Vec<Config>>,
    config: RefCell<Option<String>>,
    /// Discards responses from old loads.
    generation: Cell<u64>,
    /// Configuration and snapshot (0: only the list) asked for from outside, until they are read
    wanted: RefCell<Option<(String, u32)>>,
    /// Configuration read in progress (at startup, F5, notifications): only the
    /// latest one is applied; an earlier response that arrives late is discarded.
    configs_generation: Cell<u64>,
}

impl Ui {
    pub(crate) fn toast(&self, msg: &str) {
        self.toasts.add_toast(adw::Toast::new(crate::privileged::display_error(msg)));
    }

    /// Something could not be saved: it is seen even if the window was already closed.
    pub(crate) fn not_saved(&self, msg: &str) {
        if !self.window.is_visible() {
            self.keep_open.set(true);
            self.window.present();
        }
        self.toast(msg);
    }

    fn is_idle(&self) -> bool {
        self.busy_configs.borrow().is_empty() && self.working.get() == 0
    }

    /// The one of a configuration, as it is shown now.
    pub(crate) fn subvolume(&self, cfg: &str) -> Option<String> {
        self.configs.borrow().iter().find(|c| c.name == cfg).map(|c| c.subvolume.clone())
    }

    fn show_loading(&self) {
        self.stack.set_visible_child_name("loading");
    }

    fn show_status(&self, icon: &str, title: &str, description: &str) {
        self.status.set_icon_name(Some(icon));
        self.status.set_title(title);
        self.status.set_description(Some(&glib::markup_escape_text(description)));
        self.retry_btn.set_visible(false);
        self.first_btn.set_visible(false);
        self.stack.set_visible_child_name("status");
    }

    fn show_error(&self, title: &str, e: &zbus::Error) {
        self.show_status("dialog-error-symbolic", title, &snapper::describe_error(e));
        self.retry_btn.set_visible(true);
    }

    pub(crate) fn proxy(&self) -> Option<SnapperProxy<'static>> {
        self.proxy.borrow().clone()
    }

    pub(crate) fn current_config(&self) -> Option<String> {
        self.config.borrow().clone()
    }

    /// Shows the changes of a snapshot, in place of the ones that were open.
    pub(crate) fn open_detail(&self, page: &adw::NavigationPage, number: u32) {
        // Keep the details visible if the sidebar collapses.
        self.split.set_show_content(true);
        self.replacing_detail.set(true);
        self.drop_detail();
        self.replacing_detail.set(false);
        // With the list beside it there is nothing to slide over
        self.content_nav.set_animate_transitions(false);
        self.content_nav.push(page);
        self.content_nav.set_animate_transitions(true);
        self.columns.set_show_content(true);
        self.mark_open(Some(number));
    }

    fn drop_detail(&self) {
        self.content_nav.set_animate_transitions(false);
        self.content_nav.pop_to_page(&self.empty_page);
        self.content_nav.set_animate_transitions(true);
        self.mark_open(None);
    }

    /// Back to the snapshot list, unless another one has been opened meanwhile.
    pub(crate) fn close_detail_of(&self, cfg: &str, snapshots: &[&Snapshot]) {
        let open = self.open_snapshot.get();
        if self.current_config().as_deref() == Some(cfg) && snapshots.iter().any(|s| Some(s.number) == open) {
            self.close_detail();
        }
    }

    /// Back to the snapshot list.
    pub(crate) fn close_detail(&self) {
        // In a single column the page goes away once the list has slid over it
        // (see `connect_show_content_notify`)
        let slides = self.columns.is_collapsed() && self.columns.shows_content();
        self.columns.set_show_content(false);
        if !slides {
            self.drop_detail();
        }
    }

    /// Marks the row of the open snapshot (`number` may be either one of a pair).
    pub(crate) fn mark_open(&self, number: Option<u32>) {
        self.open_snapshot.set(number);
        for r in self.list_rows.borrow().iter() {
            r.mark(number);
        }
    }
}

/// A row of the snapshot list.
struct ListRow {
    number: u32,
    post: Option<u32>,
    check: gtk::CheckButton,
    row: adw::ActionRow,
}

impl ListRow {
    fn mark(&self, open: Option<u32>) {
        if open.is_some_and(|n| n == self.number || Some(n) == self.post) {
            self.row.add_css_class("open-snapshot");
        } else {
            self.row.remove_css_class("open-snapshot");
        }
    }
}

fn hidden_label(shown: bool) -> &'static str {
    if shown { crate::i18n::tr("Hide subvolumes again") } else { crate::i18n::tr("Show hidden subvolumes") }
}

pub fn build(app: &adw::Application) {
    let (hidden, show_hidden) = load_hidden();
    let sidebar = panes::sidebar(show_hidden);
    let snapshots = panes::snapshots();
    let (content_nav, empty_page) = panes::opened();
    let columns = panes::columns(&snapshots.page, &content_nav);
    let content_page = adw::NavigationPage::new(&columns, crate::i18n::tr("Snapshots"));

    let split = adw::NavigationSplitView::new();
    let weak_split = split.downgrade();
    let back = back_button(&snapshots.header, move || {
        if let Some(split) = weak_split.upgrade() {
            split.set_show_content(false);
        }
    });
    split.bind_property("collapsed", &back, "visible").sync_create().build();
    snapshots.header.pack_start(&snapshots.settings_btn);
    let places = tour::Places {
        cleanup: snapshots.cleanup_btn.upcast(),
        settings: snapshots.settings_btn.upcast(),
        menu: sidebar.menu_btn.upcast(),
    };
    split.set_sidebar(Some(&sidebar.page));
    split.set_content(Some(&content_page));

    let ops = crate::ops::Ops::new();
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&split));
    sidebar.overlay.add_overlay(ops.widget());
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&overlay));

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(crate::app_name())
        .default_width(960)
        .default_height(640)
        .width_request(MIN_WIDTH)
        .height_request(294)
        .content(&toasts)
        .build();
    // The other applications of the project, before the section of this one
    if let Some(related) = crate::related::install(&window, crate::APP_ID) {
        sidebar.menu.insert_section(2, None, &related);
    }

    panes::breakpoints(&window, &split, &columns);

    let ui = Rc::new(Ui {
        window,
        ops,
        sidebar_overlay: sidebar.overlay,
        window_overlay: overlay,
        toasts,
        split,
        config_list: sidebar.list,
        content_nav,
        columns,
        empty_page,
        replacing_detail: Cell::new(false),
        open_snapshot: Cell::new(None),
        snap_page: snapshots.page,
        snap_list: snapshots.list,
        stack: snapshots.stack,
        status: snapshots.status.page,
        retry_btn: snapshots.status.retry,
        first_btn: snapshots.status.first_btn,
        new_btn: snapshots.new_btn,
        settings_action: snapshots.settings_action,
        sel_count: snapshots.sel_count,
        selected: RefCell::default(),
        selected_cfg: RefCell::default(),
        listed_snapshots: RefCell::default(),
        busy_configs: RefCell::default(),
        working: Cell::new(0),
        keep_open: Cell::new(false),
        sidebar_rows: RefCell::default(),
        config_access: RefCell::default(),
        row_refresh_pending: RefCell::default(),
        reload_pending: Cell::new(false),
        list_rows: RefCell::default(),
        search_bar: snapshots.search_bar,
        search_entry: snapshots.search_entry,
        not_found: snapshots.not_found,
        hidden_configs: RefCell::new(hidden),
        show_hidden: Cell::new(show_hidden),
        hidden_menu: sidebar.about_section,
        boot: Cell::default(),
        selection_group: gio::SimpleActionGroup::new(),
        proxy: RefCell::new(None),
        configs: RefCell::new(Vec::new()),
        config: RefCell::new(None),
        generation: Cell::new(0),
        configs_generation: Cell::new(0),
        wanted: RefCell::new(None),
    });

    // ── Widget signals ──────────────────────────────────────────────
    connect_configs(&ui);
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
    selection_actions(&ui, &snapshots.view, &snapshots.scroller);
    snapshot_search(&ui);
    ui.search_bar.set_key_capture_widget(Some(&ui.snap_page));
    drop_hidden_detail(&ui);
    ui.window.add_controller(context_menu_keys());
    // Resizing does not need to query Snapper again.
    {
        let ui2 = ui.clone();
        ui.split.connect_collapsed_notify(move |_| {
            place_ops_indicator(&ui2);
            mark_current(&ui2);
        });
    }
    restore_window_state(&ui.window);
    connect_close(&ui);

    if crate::demo::is_on() {
        tour::start(&ui, places);
    }
    ui.window.present();
    connect(&ui);
}

/// Choosing a configuration opens its list.
fn connect_configs(ui: &Rc<Ui>) {
    let ui2 = ui.clone();
    let last = glib::WeakRef::<gtk::ListBoxRow>::new();
    ui.config_list.connect_row_selected(move |_, row| {
        mark_current(&ui2);
        let Some(row) = row else { return };
        let same_row = last.upgrade().as_ref() == Some(row);
        last.set(Some(row));
        let name = ui2
            .configs
            .borrow()
            .get(row.index() as usize)
            .map(|c| c.name.clone());
        // Resizing the window selects the open row again: nothing to reload
        if same_row && name == ui2.current_config() {
            return;
        }
        if let Some(name) = name {
            ui2.snap_page.set_title(&name);
            ui2.config.replace(Some(name));
            ui2.new_btn.set_sensitive(true);
            ui2.settings_action.set_enabled(true);
            let btrfs = ui2.configs.borrow().get(row.index() as usize).is_some_and(|c| c.is_btrfs());
            if let Some(action) = ui2.window.lookup_action("free-space").and_downcast::<gio::SimpleAction>() {
                action.set_enabled(btrfs);
            }
            // The list of the previous configuration disappears right away: that way
            // nothing from it can be selected (or deleted) with the new one active.
            clear_selection(&ui2);
            ui2.search_bar.set_search_mode(false);
            ui2.snap_list.remove_all();
            ui2.list_rows.borrow_mut().clear();
            ui2.show_loading();
            ui2.close_detail();
            reload(&ui2);
        }
    });
}

/// The open snapshot is closed once the list is back in its place.
fn drop_hidden_detail(ui: &Rc<Ui>) {
    let weak = Rc::downgrade(ui);
    ui.columns.connect_show_content_notify(move |columns| {
        if columns.shows_content() || !columns.is_collapsed() {
            return;
        }
        let weak = weak.clone();
        // Longer than the transition, during which the page is still seen
        glib::timeout_add_local_once(std::time::Duration::from_millis(400), move || {
            if let Some(ui) = weak.upgrade().filter(|ui| !ui.columns.shows_content()) {
                ui.drop_detail();
            }
        });
    });
}

/// The window does not close in the middle of an operation: it only hides.
fn connect_close(ui: &Rc<Ui>) {
    let ui2 = ui.clone();
    let confirmed = Rc::new(Cell::new(false));
    ui.window.connect_close_request(move |w| {
        save_window_state(w);
        // Warn if restores or deletions are running
        if ui2.is_idle() || confirmed.get() {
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
            while !ui3.is_idle() {
                glib::timeout_future(std::time::Duration::from_millis(500)).await;
            }
            if ui3.keep_open.take() {
                return;
            }
            confirmed.set(true);
            w.close();
            drop(hold);
        });
        glib::Propagation::Stop
    });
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

    {
        let a = gio::SimpleAction::new("open-snapshot", Some(&<(String, u32)>::static_variant_type()));
        let ui2 = ui.clone();
        a.connect_activate(move |_, v| {
            if let Some((config, number)) = v.and_then(|v| v.get::<(String, u32)>()) {
                open_from_outside(&ui2, config, number);
            }
        });
        ui.window.add_action(&a);
    }

    {
        let a = gio::SimpleAction::new("from-launcher", Some(glib::VariantTy::STRING));
        let ui2 = ui.clone();
        a.connect_activate(move |_, v| {
            if let Some(name) = v.and_then(|v| v.get::<String>()) {
                when_loaded(&ui2, name);
            }
        });
        ui.window.add_action(&a);
    }

    action("tour", |ui| {
        if let Err(e) = crate::spawn(&["--tour"]) {
            ui.toast(&e.to_string());
        }
    });
    if tray::offered() {
        let a = gio::SimpleAction::new_stateful("tray", None, &tray::is_enabled().to_variant());
        let ui2 = ui.clone();
        a.connect_activate(move |a, _| {
            let on = !tray::is_enabled();
            match tray::set_enabled(on) {
                Ok(()) => a.set_state(&on.to_variant()),
                Err(e) => ui2.toast(&crate::trf!("Could not save settings: {e}", e = e)),
            }
        });
        ui.window.add_action(&a);
    }

    action("free-space", free_space_dialog);
    action("shortcuts", shortcuts_dialog);
    {
        // No state: GTK would add a mark, and this menu has none. The text says it.
        let a = gio::SimpleAction::new("show-hidden", None);
        let ui2 = ui.clone();
        a.connect_activate(move |_, _| {
            let on = !ui2.show_hidden.get();
            ui2.show_hidden.set(on);
            ui2.hidden_menu.remove(0);
            ui2.hidden_menu.insert(0, Some(hidden_label(on)), Some("win.show-hidden"));
            save_hidden(&ui2);
            apply_hidden(&ui2, None);
        });
        ui.window.add_action(&a);
    }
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
        let menu = snapshot_context_menu(0, 0, false);
        assert_eq!(menu.n_items(), 4);
        let section = |i| menu.item_link(i, "section").unwrap();
        let values = |model: gio::MenuModel, attr: &str| {
            (0..model.n_items()).map(|i| {
                model.item_attribute_value(i, attr, None).unwrap().get::<String>().unwrap()
            }).collect::<Vec<_>>()
        };
        assert_eq!(values(section(0), "action"), ["snap.multicompare", "snap.edit", "snap.delete"]);
        for (i, action) in [(0, "snap.multicompare"), (1, "snap.edit"), (2, "snap.delete")] {
            let slot = section(0).item_attribute_value(i, "custom", None).unwrap();
            assert_eq!(slot.str(), Some(action));
        }
        assert_eq!(values(section(2), "action"), ["snap.explore"]);
        assert_eq!(values(section(2), "custom"), ["snap.explore"]);
        assert_eq!(values(section(3), "action"), ["sel.all"]);
        assert_eq!(cleanup_options("snap.cleanup", true).n_items(), 4);
        assert_eq!(cleanup_options("snap.cleanup", false).n_items(), 3);

        // On a row outside the selection, its own actions
        let menu = snapshot_context_menu(3, 0, true);
        assert_eq!(values(menu.item_link(0, "section").unwrap(), "action")[2], "snap.delete");
        assert_eq!(values(menu.item_link(3, "section").unwrap(), "action"), ["sel.all", "sel.none"]);
        // On several selected snapshots, what can be done with all of them
        let menu = snapshot_context_menu(3, 4, true);
        assert_eq!(menu.n_items(), 3);
        assert_eq!(values(menu.item_link(0, "section").unwrap(), "action"), ["sel.compare", "sel.delete"]);
        assert!(values(menu.item_link(0, "section").unwrap(), "label").iter().all(|l| l.contains('4')));
    }

    #[test]
    fn hidden_configurations() {
        let c = |n: &str| Config { name: n.into(), subvolume: "/".into(), attrs: Default::default() };
        let configs = [c("root"), c("home"), c("srv")];
        let mut hidden = std::collections::BTreeSet::from(["root".to_string(), "gone".to_string()]);
        assert!(forget_missing(&mut hidden, &configs));
        assert!(!forget_missing(&mut hidden, &configs));
        assert_eq!(hidden.iter().collect::<Vec<_>>(), ["root"]);
        // The first one that is shown, unless the one asked for is
        assert_eq!(visible_choice(&configs, &hidden, false, None), Some(1));
        assert_eq!(visible_choice(&configs, &hidden, false, Some("srv")), Some(2));
        assert_eq!(visible_choice(&configs, &hidden, false, Some("root")), Some(1));
        assert_eq!(visible_choice(&configs, &hidden, true, Some("root")), Some(0));
        hidden.extend(["home".to_string(), "srv".to_string()]);
        assert_eq!(visible_choice(&configs, &hidden, false, None), None);
    }

    use super::*;

}
