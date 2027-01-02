use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use futures_util::StreamExt;
use gtk::{gio, glib};

use crate::browser::push_detail;
use crate::settings;
use crate::snapper::{self, Config, Snapshot, SnapperProxy};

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

/// Something is being saved: closing the window waits for it until this is dropped.
pub(crate) struct Working(Rc<Ui>);

impl Drop for Working {
    fn drop(&mut self) {
        self.0.working.set(self.0.working.get() - 1);
    }
}

pub(crate) fn working(ui: &Rc<Ui>) -> Working {
    ui.working.set(ui.working.get() + 1);
    Working(ui.clone())
}

/// Same for several: all of them or none.
pub(crate) fn lock_configs(ui: &Rc<Ui>, configs: &[String]) -> Option<Vec<ConfigLock>> {
    configs.iter().map(|cfg| lock_config(ui, cfg)).collect()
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

fn hidden_label(shown: bool) -> &'static str {
    if shown { crate::i18n::tr("Hide subvolumes again") } else { crate::i18n::tr("Show hidden subvolumes") }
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
    let (hidden, show_hidden) = load_hidden();
    about_section.append(Some(hidden_label(show_hidden)), Some("win.show-hidden"));
    about_section.append_submenu(Some(crate::i18n::tr("Appearance")), &crate::appearance::menu());
    about_section.append_submenu(Some(crate::i18n::tr("Language")), &crate::i18n::language_menu());
    if tray::offered() {
        about_section.append(Some(crate::i18n::tr("Show in the system tray")), Some("win.tray"));
    }
    about_section.append(Some(crate::i18n::tr("Tour")), Some("win.tour"));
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
        .icon_name("applications-system-symbolic")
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
    // The same height as the path bar of the explorer, which may be beside it
    list_page.append(&clamp(heading_row.upcast_ref(), 6, 6));
    list_page.append(&list_scroller);
    let not_found = adw::StatusPage::builder()
        .icon_name("system-search-symbolic")
        .title(crate::i18n::tr("No results"))
        .vexpand(true)
        .visible(false)
        .build();
    not_found.bind_property("visible", &list_scroller, "visible").invert_boolean().build();
    list_page.append(&not_found);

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
    let first_btn = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text(crate::i18n::tr("New snapshot"))
        .action_name("win.new-snapshot")
        .halign(gtk::Align::Center)
        .width_request(48)
        .height_request(48)
        .css_classes(["circular", "suggested-action"])
        .visible(false)
        .build();
    let status_buttons = gtk::Box::new(gtk::Orientation::Vertical, 6);
    status_buttons.append(&retry);
    status_buttons.append(&first_btn);
    status.set_child(Some(&status_buttons));

    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .build();
    stack.add_named(&spinner, Some("loading"));
    stack.add_named(&status, Some("status"));
    stack.add_named(&list_page, Some("list"));

    let sel_count = crate::selection::counter();

    let snap_overlay = gtk::Overlay::new();
    snap_overlay.set_child(Some(&stack));
    snap_overlay.add_overlay(&sel_count);
    let search_entry = gtk::SearchEntry::builder()
        .placeholder_text(crate::i18n::tr("Search snapshots"))
        .hexpand(true)
        .build();
    let search_bar = gtk::SearchBar::builder()
        .child(&adw::Clamp::builder().maximum_size(500).child(&search_entry).build())
        .build();
    search_bar.connect_entry(&search_entry);
    let search_btn = gtk::ToggleButton::builder()
        .icon_name("system-search-symbolic")
        .tooltip_text(crate::i18n::tr("Search (Ctrl+F)"))
        .build();
    search_btn.bind_property("active", &search_bar, "search-mode-enabled").bidirectional().build();
    settings_action.bind_property("enabled", &search_btn, "sensitive").sync_create().build();
    header.pack_end(&search_btn);
    let snap_view = adw::ToolbarView::new();
    snap_view.add_top_bar(&header);
    snap_view.add_top_bar(&search_bar);
    snap_view.set_content(Some(&snap_overlay));
    let snap_page = adw::NavigationPage::new(&snap_view, crate::i18n::tr("Snapshots"));

    // ── Content: the open snapshot ──────────────────────────────────
    let empty_view = adw::ToolbarView::new();
    empty_view.add_top_bar(&adw::HeaderBar::builder().show_title(false).build());
    empty_view.set_content(Some(
        &adw::StatusPage::builder()
            .icon_name("folder-symbolic")
            .title(crate::i18n::tr("Select a snapshot to explore it"))
            .css_classes(["compact"])
            .build(),
    ));
    let empty_page = adw::NavigationPage::new(&empty_view, crate::app_name());
    let content_nav = adw::NavigationView::new();
    content_nav.add(&empty_page);
    let detail_page = adw::NavigationPage::new(&content_nav, crate::app_name());
    let columns = adw::NavigationSplitView::builder()
        .collapsed(true)
        .min_sidebar_width(360.0)
        .max_sidebar_width(480.0)
        .sidebar_width_fraction(0.36)
        .sidebar(&snap_page)
        .content(&detail_page)
        .build();
    let content_page = adw::NavigationPage::new(&columns, crate::i18n::tr("Snapshots"));

    let split = adw::NavigationSplitView::new();
    let weak_split = split.downgrade();
    let back = back_button(&header, move || {
        if let Some(split) = weak_split.upgrade() {
            split.set_show_content(false);
        }
    });
    split.bind_property("collapsed", &back, "visible").sync_create().build();
    header.pack_start(&settings_btn);
    let places = tour::Places { cleanup: cleanup_now_btn.upcast(), settings: settings_btn.upcast(), menu: menu_btn.clone().upcast() };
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
        .width_request(MIN_WIDTH)
        .height_request(294)
        .content(&toasts)
        .build();
    // The other applications of the project, before the section of this one
    if let Some(related) = crate::related::install(&window, crate::APP_ID) {
        menu.insert_section(2, None, &related);
    }

    // Beside the sidebar, the content also has its minimum width
    let bp = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        660.0,
        adw::LengthUnit::Sp,
    ));
    bp.add_setter(&split, "collapsed", Some(&true.to_value()));
    window.add_breakpoint(bp);
    // Subvolumes, snapshots and explorer side by side
    let wide = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MinWidth,
        1300.0,
        adw::LengthUnit::Sp,
    ));
    wide.add_setter(&columns, "collapsed", Some(&false.to_value()));
    window.add_breakpoint(wide);

    let ui = Rc::new(Ui {
        window,
        ops,
        sidebar_overlay,
        window_overlay: overlay,
        toasts,
        split,
        config_list,
        content_nav,
        columns,
        empty_page,
        replacing_detail: Cell::new(false),
        open_snapshot: Cell::new(None),
        snap_page,
        snap_list,
        stack,
        status,
        retry_btn: retry,
        first_btn,
        new_btn,
        settings_action,
        sel_count,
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
        search_bar,
        search_entry,
        not_found,
        hidden_configs: RefCell::new(hidden),
        show_hidden: Cell::new(show_hidden),
        hidden_menu: about_section,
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
    {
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
    selection_actions(&ui, &snap_view, &list_scroller);
    snapshot_search(&ui);
    ui.search_bar.set_key_capture_widget(Some(&ui.snap_page));
    {
        let weak = Rc::downgrade(&ui);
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
    {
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

    if crate::demo::is_on() {
        tour::start(&ui, places);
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

        let wanted = ui.wanted.borrow().as_ref().map(|(config, _)| config.clone());
        load_configs(&ui, wanted);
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

/// The snapshot `number` as the list shows it: a pre and its post together.
fn with_its_pair(snaps: &[Snapshot], number: u32) -> Option<(Snapshot, Option<Snapshot>)> {
    let find = |number: u32| snaps.iter().find(|s| s.number == number);
    let asked = find(number)?;
    let pre = if asked.kind == 2 { find(asked.pre_number).unwrap_or(asked) } else { asked };
    let post = snaps.iter().find(|s| pre.kind == 1 && s.kind == 2 && s.pre_number == pre.number);
    Some((pre.clone(), post.cloned()))
}

/// Shows a configuration and, if `number` is not 0, one of its snapshots.
fn open_from_outside(ui: &Rc<Ui>, config: String, number: u32) {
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

fn loading(ui: &Ui) -> bool {
    ui.stack.visible_child_name().is_none_or(|child| child == "loading")
}

/// Opens the dialog of an action of the launcher, once it is known which configuration is open.
fn when_loaded(ui: &Rc<Ui>, name: String) {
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
const LAUNCHER_ACTIONS: [&str; 3] = ["new-snapshot", "routines", "new-config"];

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

/// Context menu on right click, long press on touch screens or the Menu key.
/// Menu actions are looked up from `widget` upwards. `build` makes the menu
/// each time it opens, for what is selected then; if it is empty nothing opens.
pub(crate) fn attach_context_menu(widget: &impl IsA<gtk::Widget>, build: impl Fn() -> gio::Menu + 'static) {
    let show = {
        let widget = widget.clone().upcast::<gtk::Widget>().downgrade();
        let build = Rc::new(build);
        move |x: f64, y: f64| {
            let Some(widget) = widget.upgrade() else { return };
            let menu = build();
            if menu.n_items() == 0 {
                return;
            }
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
    {
        let show = show.clone();
        long.connect_pressed(move |g, x, y| {
            g.set_state(gtk::EventSequenceState::Claimed);
            show(x, y);
        });
    }
    widget.add_controller(long);
    let group = gio::SimpleActionGroup::new();
    let open = gio::SimpleAction::new("open", None);
    let weak = widget.clone().upcast::<gtk::Widget>().downgrade();
    open.connect_activate(move |_, _| {
        if let Some(w) = weak.upgrade() {
            show(24.0, f64::from(w.height().min(48)) / 2.0);
        }
    });
    group.add_action(&open);
    widget.insert_action_group("context", Some(&group));
}

/// Activates `action` for the row that has the keyboard focus. In a list view
/// the focus is on GTK's own row, which contains the widget with the actions.
pub(crate) fn activate_on_focus(window: &impl IsA<gtk::Root>, action: &str) -> bool {
    let Some(focus) = window.as_ref().focus() else { return false };
    // From the inside out: a row before the list that contains it
    focus.first_child().is_some_and(|child| child.activate_action(action, None).is_ok())
        || focus.activate_action(action, None).is_ok()
}

/// Keys for the whole of a page. GTK's lists have their own Ctrl+A, so these go
/// first, except while typing in a text field.
pub(crate) fn page_keys(
    handle: impl Fn(gtk::gdk::Key, gtk::gdk::ModifierType) -> bool + 'static,
) -> gtk::EventControllerKey {
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |keys, key, _, mods| {
        let typing = keys.widget().and_then(|w| w.root()).and_then(|r| r.focus()).is_some_and(|w| w.is::<gtk::Text>());
        if !typing && handle(key, mods) { glib::Propagation::Stop } else { glib::Propagation::Proceed }
    });
    keys
}

/// The Menu key (or Shift+F10) opens the context menu of the focused row.
pub(crate) fn context_menu_keys() -> gtk::EventControllerKey {
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(|keys, key, _, mods| {
        let shift = mods.contains(gtk::gdk::ModifierType::SHIFT_MASK);
        if key != gtk::gdk::Key::Menu && !(key == gtk::gdk::Key::F10 && shift) {
            return glib::Propagation::Proceed;
        }
        let root = keys.widget().and_then(|w| w.root());
        if root.is_some_and(|root| activate_on_focus(&root, "context.open")) {
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    keys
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
    fn the_launcher_only_has_known_actions() {
        let launcher = include_str!("../data/io.github.jsunyermias.Checkpoints.desktop");
        let asked: Vec<_> = launcher.lines().filter_map(|l| l.strip_prefix("Exec=snapper-gtk --action=")).collect();
        assert_eq!(asked, super::LAUNCHER_ACTIONS);
        assert!(launcher.contains(&format!("\nActions={};\n", asked.join(";"))));
    }

    #[test]
    fn a_snapshot_asked_for_brings_its_pair() {
        let snap = |number, kind, pre_number| Snapshot { subvolume: "/".into(),
            number, kind, pre_number, date: 0, user: 0, description: String::new(), cleanup: String::new(), userdata: Default::default(),
        };
        let snaps = [snap(1, 0, 0), snap(2, 1, 0), snap(3, 2, 2), snap(4, 2, 9)];
        let numbers = |n| with_its_pair(&snaps, n).map(|(pre, post)| (pre.number, post.map(|p| p.number)));
        assert_eq!([1, 2, 3, 4, 5].map(numbers), [Some((1, None)), Some((2, Some(3))), Some((2, Some(3))), Some((4, None)), None]);
    }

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
