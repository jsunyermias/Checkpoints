//! The parts of the main window, before they are joined to each other. What they do is in `window.rs`.

use super::cleanup_now_items;
use crate::i18n::tr;
use adw::prelude::*;
use gtk::gio;

/// The list of configurations, with the main menu.
pub(super) struct Sidebar {
    pub page: adw::NavigationPage,
    pub list: gtk::ListBox,
    pub overlay: gtk::Overlay,
    pub menu_btn: gtk::MenuButton,
    pub menu: gio::Menu,
    /// Its last section, which starts with the hidden subvolumes
    pub about_section: gio::Menu,
}

fn main_menu(show_hidden: bool) -> (gio::Menu, gio::Menu) {
    let menu = gio::Menu::new();
    menu.append(Some(tr("New configuration…")), Some("win.new-config"));
    menu.append(Some(tr("Automatic routines")), Some("win.routines"));
    // Only what does not depend on the open configuration: its actions are in
    // the ⋮ menu of the snapshot list, whose header shows its name
    let about_section = gio::Menu::new();
    about_section.append(Some(super::hidden_label(show_hidden)), Some("win.show-hidden"));
    about_section.append_submenu(Some(tr("Appearance")), &crate::appearance::menu());
    about_section.append_submenu(Some(tr("Language")), &crate::language::language_menu());
    if crate::tray::offered() {
        about_section.append(Some(tr("Show in the system tray")), Some("win.tray"));
    }
    about_section.append(Some(tr("Tour")), Some("win.tour"));
    about_section.append(Some(tr("Keyboard shortcuts")), Some("win.shortcuts"));
    about_section.append(Some(tr("About Checkpoints")), Some("win.about"));
    menu.append_section(None, &about_section);
    (menu, about_section)
}

pub(super) fn sidebar(show_hidden: bool) -> Sidebar {
    let config_list = gtk::ListBox::new();
    config_list.add_css_class("navigation-sidebar");

    let sidebar_view = adw::ToolbarView::new();
    let (menu, about_section) = main_menu(show_hidden);
    let main_menu = crate::menu::popover(&menu);
    crate::menu::limit_submenu(&main_menu, tr("Language"), 13);
    let menu_btn = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text(tr("Main menu"))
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
    Sidebar { page: sidebar_page, list: config_list, overlay: sidebar_overlay, menu_btn, menu, about_section }
}

/// The snapshots of the open configuration.
pub(super) struct Snapshots {
    pub page: adw::NavigationPage,
    pub view: adw::ToolbarView,
    pub header: adw::HeaderBar,
    pub settings_btn: gtk::Button,
    pub settings_action: gio::SimpleAction,
    pub new_btn: gtk::Button,
    pub cleanup_btn: gtk::MenuButton,
    pub list: gtk::ListBox,
    pub scroller: gtk::ScrolledWindow,
    pub not_found: adw::StatusPage,
    pub stack: gtk::Stack,
    pub status: Status,
    pub sel_count: crate::motion::Fading<gtk::Label>,
    pub search_bar: gtk::SearchBar,
    pub search_entry: gtk::SearchEntry,
}

/// What is in the place of the list when there is nothing to show in it.
pub(super) struct Status {
    pub page: adw::StatusPage,
    pub retry: gtk::Button,
    pub first_btn: gtk::Button,
}

fn new_button() -> gtk::Button {
    gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text(tr("New snapshot"))
        .sensitive(false)
        .css_classes(["flat"])
        .valign(gtk::Align::Center)
        .build()
}

/// Heading above the list (outside its scroll, so it stays visible), so it is clear what the rows are, with
/// “New snapshot” beside it and “Clean up now” for this configuration on the right.
fn heading(new_btn: &gtk::Button) -> (gtk::Box, gtk::MenuButton) {
    let snap_heading = gtk::Label::builder()
        .label(tr("Snapshots"))
        .xalign(0.0)
        .css_classes(["heading"])
        .build();
    let cleanup_now_btn = gtk::MenuButton::builder()
        .child(&adw::ButtonContent::builder()
            .icon_name("user-trash-symbolic")
            .label(tr("Clean up now"))
            .build())
        .menu_model(&cleanup_now_items("win"))
        .css_classes(["flat"])
        .hexpand(true)
        .halign(gtk::Align::End)
        .build();
    let heading_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    heading_row.append(&snap_heading);
    heading_row.append(new_btn);
    heading_row.append(&cleanup_now_btn);
    (heading_row, cleanup_now_btn)
}

/// The same width and side margins for the heading and the list, so the button lines up with the rows.
fn clamp(child: &impl IsA<gtk::Widget>, top: i32, bottom: i32) -> adw::Clamp {
    adw::Clamp::builder()
        .maximum_size(800)
        .margin_top(top)
        .margin_bottom(bottom)
        .margin_start(12)
        .margin_end(12)
        .child(child)
        .build()
}

fn status() -> Status {
    let status = adw::StatusPage::new();
    let retry = gtk::Button::builder()
        .label(tr("Retry"))
        .action_name("win.refresh")
        .halign(gtk::Align::Center)
        .css_classes(["pill"])
        .build();
    let first_btn = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text(tr("New snapshot"))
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
    Status { page: status, retry, first_btn }
}

fn search() -> (gtk::SearchBar, gtk::SearchEntry, gtk::ToggleButton) {
    let search_entry = gtk::SearchEntry::builder()
        .placeholder_text(tr("Search snapshots"))
        .hexpand(true)
        .build();
    let search_bar = gtk::SearchBar::builder()
        .child(&adw::Clamp::builder().maximum_size(500).child(&search_entry).build())
        .build();
    search_bar.connect_entry(&search_entry);
    let search_btn = gtk::ToggleButton::builder()
        .icon_name("system-search-symbolic")
        .tooltip_text(tr("Search (Ctrl+F)"))
        .build();
    search_btn.bind_property("active", &search_bar, "search-mode-enabled").bidirectional().build();
    (search_bar, search_entry, search_btn)
}

pub(super) fn snapshots() -> Snapshots {
    let new_btn = new_button();
    // Settings of the open configuration: in the main menu (and Ctrl+,)
    let settings_action = gio::SimpleAction::new("config-settings", None);
    settings_action.set_enabled(false);

    let header = adw::HeaderBar::new();
    // Settings of the open configuration (disabled with its action when none is open)
    let settings_btn = gtk::Button::builder()
        .icon_name("applications-system-symbolic")
        .tooltip_text(tr("Configuration settings…").trim_end_matches(['…', '.']))
        .action_name("win.config-settings")
        .build();

    let snap_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .valign(gtk::Align::Start)
        .css_classes(["boxed-list"])
        .build();
    crate::selection::select_with_space(&snap_list);

    let (heading_row, cleanup_btn) = heading(&new_btn);
    settings_action.bind_property("enabled", &cleanup_btn, "sensitive").sync_create().build();
    let list_scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&clamp(&snap_list, 0, 18))
        .build();
    let list_page = gtk::Box::new(gtk::Orientation::Vertical, 0);
    // The same height as the path bar of the explorer, which may be beside it
    list_page.append(&clamp(&heading_row, 6, 6));
    list_page.append(&list_scroller);
    let not_found = adw::StatusPage::builder()
        .icon_name("system-search-symbolic")
        .title(tr("No results"))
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

    crate::motion::show_late(&spinner);

    let status = status();
    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .build();
    stack.add_named(&spinner, Some("loading"));
    stack.add_named(&status.page, Some("status"));
    stack.add_named(&list_page, Some("list"));

    let sel_count = crate::selection::counter();

    let snap_overlay = gtk::Overlay::new();
    snap_overlay.set_child(Some(&stack));
    snap_overlay.add_overlay(&*sel_count);
    let (search_bar, search_entry, search_btn) = search();
    settings_action.bind_property("enabled", &search_btn, "sensitive").sync_create().build();
    header.pack_end(&search_btn);
    let snap_view = adw::ToolbarView::new();
    snap_view.add_top_bar(&header);
    snap_view.add_top_bar(&search_bar);
    snap_view.set_content(Some(&snap_overlay));
    let snap_page = adw::NavigationPage::new(&snap_view, tr("Snapshots"));
    Snapshots {
        page: snap_page,
        view: snap_view,
        header,
        settings_btn,
        settings_action,
        new_btn,
        cleanup_btn,
        list: snap_list,
        scroller: list_scroller,
        not_found,
        stack,
        status,
        sel_count,
        search_bar,
        search_entry,
    }
}

/// Where the open snapshot goes, and the page that it has while none is open.
pub(super) fn opened() -> (adw::NavigationView, adw::NavigationPage) {
    let empty_view = adw::ToolbarView::new();
    empty_view.add_top_bar(&adw::HeaderBar::builder().show_title(false).build());
    empty_view.set_content(Some(
        &adw::StatusPage::builder()
            .icon_name("folder-symbolic")
            .title(tr("Select a snapshot to explore it"))
            .css_classes(["compact"])
            .build(),
    ));
    let empty_page = adw::NavigationPage::new(&empty_view, crate::app_name());
    let content_nav = adw::NavigationView::new();
    content_nav.add(&empty_page);
    (content_nav, empty_page)
}

/// The snapshots and the open one: two columns when there is room.
pub(super) fn columns(snap_page: &adw::NavigationPage, content_nav: &adw::NavigationView) -> adw::NavigationSplitView {
    let detail_page = adw::NavigationPage::new(content_nav, crate::app_name());
    adw::NavigationSplitView::builder()
        .collapsed(true)
        .min_sidebar_width(360.0)
        .max_sidebar_width(480.0)
        .sidebar_width_fraction(0.36)
        .sidebar(snap_page)
        .content(&detail_page)
        .build()
}

/// How many columns the window has, according to its width.
pub(super) fn breakpoints(window: &adw::ApplicationWindow, split: &adw::NavigationSplitView, columns: &adw::NavigationSplitView) {
    // Beside the sidebar, the content also has its minimum width
    let bp = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        660.0,
        adw::LengthUnit::Sp,
    ));
    bp.add_setter(split, "collapsed", Some(&true.to_value()));
    window.add_breakpoint(bp);
    // Subvolumes, snapshots and explorer side by side
    let wide = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MinWidth,
        1300.0,
        adw::LengthUnit::Sp,
    ));
    wide.add_setter(columns, "collapsed", Some(&false.to_value()));
    window.add_breakpoint(wide);
}
