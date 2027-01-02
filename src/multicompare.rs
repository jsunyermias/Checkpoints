use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use crate::breadcrumbs::{canonical, edited_path};
use crate::browser::ExplorerAction;
use crate::changes::{Class, Tree};
use crate::i18n::tr;
use crate::snapper::{self, SnapperProxy, Snapshot};
use crate::window::Ui;

const MAX_PANELS: usize = 4;

struct Panel {
    frame: gtk::Frame,
    remove: gtk::Button,
    selector: gtk::DropDown,
    crumbs: gtk::Box,
    scroll_path: gtk::ScrolledWindow,
    address: gtk::Entry,
    edit: gtk::ToggleButton,
    up: gtk::Button,
    search: gtk::SearchEntry,
    list: gtk::ListBox,
    status: gtk::Label,
    entries: RefCell<Vec<(PathBuf, gtk::CheckButton)>>,
    /// Selects or deselects everything shown
    all: gtk::CheckButton,
    count: gtk::Label,
    /// The circles are being set all at once
    updating: Cell<bool>,
    path: RefCell<PathBuf>,
    filter: Cell<Option<Class>>,
    unchanged: Cell<bool>,
    /// What changed from this snapshot to the current system. Only read to filter.
    changes: RefCell<Option<(u32, Arc<Tree>)>>,
    ready: Cell<bool>,
    generation: Cell<u64>,
}

struct Comparison {
    window: glib::WeakRef<adw::Window>,
    ui: std::rc::Weak<Ui>,
    grid: gtk::Grid,
    add: glib::WeakRef<gtk::Button>,
    align: glib::WeakRef<gtk::Button>,
    proxy: SnapperProxy<'static>,
    config: String,
    subvolume: PathBuf,
    btrfs: bool,
    snapshots: Vec<Snapshot>,
    panels: RefCell<Vec<Rc<Panel>>>,
    active: RefCell<std::rc::Weak<Panel>>,
    /// The focus is being moved with the keyboard, not by GTK on its own
    keyboard: Rc<Cell<bool>>,
}

pub(crate) fn open(ui: &Rc<Ui>, config: &str, selected: Vec<u32>) {
    let Some(proxy) = ui.proxy() else { return };
    // A second ListSnapshots can queue behind a long-running quota calculation.
    let Some(mut snapshots) = ui
        .listed_snapshots
        .borrow()
        .as_ref()
        .filter(|(name, _)| name == config && ui.current_config().as_deref() == Some(config))
        .map(|(_, rows)| rows.clone())
    else {
        return ui.toast(tr("No selected snapshots are available"));
    };
    let config = config.to_owned();
    let ui = ui.clone();
    glib::spawn_future_local(async move {
        snapshots.retain(|snapshot| snapshot.number != 0);
        snapshots.sort_by_key(|snapshot| std::cmp::Reverse(snapshot.number));
        let selected: Vec<_> = selected
            .into_iter()
            .filter(|number| snapshots.iter().any(|snapshot| snapshot.number == *number))
            .collect();
        if selected.is_empty() {
            return ui.toast(tr("No selected snapshots are available"));
        }
        let selected = if selected.len() > MAX_PANELS {
            choose_snapshots(&ui, &snapshots, &selected).await
        } else {
            selected
        };
        if !selected.is_empty() {
            show(&ui, proxy, config, snapshots, selected);
        }
    });
}

fn snapshot_label(snapshot: &Snapshot) -> String {
    if snapshot.description.is_empty() {
        format!("#{}", snapshot.number)
    } else {
        format!(
            "#{} · {}",
            snapshot.number,
            crate::changes::display(&snapshot.description)
        )
    }
}

async fn choose_snapshots(ui: &Ui, snapshots: &[Snapshot], selected: &[u32]) -> Vec<u32> {
    let dialog = adw::AlertDialog::new(Some(tr("Choose up to four snapshots")), None);
    dialog.add_response("cancel", tr("_Cancel"));
    dialog.add_response("open", tr("Open"));
    dialog.set_response_enabled("open", false);
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .build();
    let count = Rc::new(Cell::new(0));
    let mut choices = Vec::new();
    for snapshot in snapshots
        .iter()
        .filter(|snapshot| selected.contains(&snapshot.number))
    {
        let button = gtk::CheckButton::with_label(&snapshot_label(snapshot));
        let count = count.clone();
        let dialog = dialog.downgrade();
        button.connect_toggled(move |button| {
            let selected = if button.is_active() {
                count.get() + 1
            } else {
                count.get() - 1
            };
            count.set(selected);
            if let Some(dialog) = dialog.upgrade() {
                dialog.set_response_enabled("open", (1..=MAX_PANELS).contains(&selected));
            }
        });
        list.append(&button);
        choices.push((snapshot.number, button));
    }
    let scroll = gtk::ScrolledWindow::builder()
        .min_content_height(120)
        .max_content_height(240)
        .propagate_natural_height(true)
        .child(&list)
        .build();
    dialog.set_extra_child(Some(&scroll));
    if dialog.choose_future(Some(&ui.window)).await == "open" {
        choices
            .into_iter()
            .filter_map(|(number, button)| button.is_active().then_some(number))
            .collect()
    } else {
        Vec::new()
    }
}

fn icon(name: &str, label: &str) -> gtk::Button {
    let button = gtk::Button::builder()
        .icon_name(name)
        .tooltip_text(label)
        .build();
    button.update_property(&[gtk::accessible::Property::Label(label)]);
    button
}

pub(crate) fn install_style(display: &gtk::gdk::Display) {
    let css = gtk::CssProvider::new();
    css.load_from_string(
        r#"
        .multicomparison-panel {
            border: 1px solid alpha(currentColor, 0.12);
            border-radius: 12px;
            padding: 8px;
            background-color: @view_bg_color;
            transition: background-color 150ms ease;
        }
        .multicomparison-panel.active-panel {
            background-color: mix(@view_bg_color, @window_fg_color, 0.075);
        }
        button.remove-explorer {
            color: @destructive_color;
            background-color: alpha(@destructive_color, 0.11);
        }
        button.remove-explorer:hover { background-color: alpha(@destructive_color, 0.21); }
        button.remove-explorer:disabled { background-color: transparent; }
        button.compare-maximize {
            min-width: 24px;
            min-height: 24px;
            padding: 0;
            margin: 0 0 0 6px;
            border-radius: 100%;
            background-color: alpha(currentColor, 0.10);
        }
        button.compare-maximize:hover { background-color: alpha(currentColor, 0.18); }
        button.compare-maximize:active { background-color: alpha(currentColor, 0.25); }
        .multicomparison-panel list.explorer-files { background: transparent; }
        list.explorer-files > row { border-radius: 7px; }
        list.explorer-files > row:dir(ltr) { padding: 4px 6px 4px 0; }
        list.explorer-files > row:dir(rtl) { padding: 4px 0 4px 6px; }
        list.explorer-files > row > box.header:dir(ltr) { margin-left: 0; }
        list.explorer-files > row > box.header:dir(rtl) { margin-right: 0; }
    "#,
    );
    gtk::style_context_add_provider_for_display(
        display,
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

fn window_controls(parent: &adw::ApplicationWindow, window: &adw::Window, header: &adw::HeaderBar) {
    // GTK omits the native maximize button for transient modal windows.
    header.set_decoration_layout(Some(":close"));
    let button = gtk::Button::builder()
        .valign(gtk::Align::Center)
        .css_classes(["flat", "circular", "compare-maximize"])
        .build();
    let update = |window: &adw::Window, button: &gtk::Button| {
        let (name, label) = if window.is_maximized() {
            ("window-restore-symbolic", "Restore")
        } else {
            ("window-maximize-symbolic", "Maximize")
        };
        let label = glib::dgettext(Some("gtk40"), label);
        button.set_icon_name(name);
        button.set_tooltip_text(Some(&label));
        button.update_property(&[gtk::accessible::Property::Label(label.as_str())]);
    };
    update(window, &button);
    let weak = window.downgrade();
    button.connect_clicked(move |_| {
        if let Some(window) = weak.upgrade() {
            if window.is_maximized() {
                window.unmaximize();
            } else {
                window.maximize();
            }
        }
    });
    header.pack_end(&button);
    window.connect_maximized_notify(move |window| update(window, &button));

    // The compositor can target the parent even while the modal is active.
    let weak = window.downgrade();
    let maximize = parent.connect_maximized_notify(move |parent| {
        if let Some(child) = weak.upgrade().filter(|w| w.is_mapped()) {
            if parent.is_maximized() && !parent.is_fullscreen() {
                parent.unmaximize();
                child.maximize();
                child.present();
            }
        }
    });
    let weak = window.downgrade();
    let fullscreen = parent.connect_fullscreened_notify(move |parent| {
        if let Some(child) = weak.upgrade().filter(|w| w.is_mapped()) {
            if parent.is_fullscreen() {
                parent.unfullscreen();
                child.maximize();
                child.present();
            }
        }
    });
    let parent = parent.downgrade();
    let handlers = Cell::new(Some((maximize, fullscreen)));
    window.connect_unrealize(move |_| {
        if let (Some(parent), Some((maximize, fullscreen))) = (parent.upgrade(), handlers.take()) {
            parent.disconnect(maximize);
            parent.disconnect(fullscreen);
        }
    });
}

/// The keys of the window, which are for the active explorer.
fn connect_keys(comparison: &Rc<Comparison>, window: &adw::Window) {
    let shortcuts = gtk::EventControllerKey::new();
    shortcuts.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(comparison);
    shortcuts.connect_key_pressed(move |_, key, _, mods| {
        let Some(state) = weak.upgrade() else {
            return glib::Propagation::Proceed;
        };
        use gtk::gdk::Key;
        if matches!(key, Key::Tab | Key::ISO_Left_Tab | Key::Up | Key::Down | Key::Left | Key::Right) {
            state.keyboard.set(true);
            let keyboard = state.keyboard.clone();
            glib::idle_add_local_once(move || keyboard.set(false));
        }
        if key == Key::F5 || (key == Key::r && mods.contains(gtk::gdk::ModifierType::CONTROL_MASK)) {
            refresh_all(&state);
            return glib::Propagation::Stop;
        }
        let active = state.active.borrow().upgrade();
        if let Some(panel) = active {
            if key == Key::f && mods.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
                panel.search.set_visible(true);
                panel.search.grab_focus();
                return glib::Propagation::Stop;
            }
            if key == gtk::gdk::Key::l && mods.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
                panel.edit.set_active(true);
                panel.address.grab_focus();
                panel.address.select_region(0, -1);
                return glib::Propagation::Stop;
            }
            if key == gtk::gdk::Key::Up && mods.contains(gtk::gdk::ModifierType::ALT_MASK) {
                if panel.up.is_sensitive() {
                    panel.up.emit_clicked();
                }
                return glib::Propagation::Stop;
            }
            if key == gtk::gdk::Key::Escape && panel.edit.is_active() {
                panel.edit.set_active(false);
                panel.edit.grab_focus();
                return glib::Propagation::Stop;
            }
        }
        glib::Propagation::Proceed
    });
    window.add_controller(shortcuts);
    let weak = Rc::downgrade(comparison);
    let keys = crate::window::page_keys(move |key, mods| {
        use gtk::gdk::{Key, ModifierType};
        let Some(state) = weak.upgrade() else { return false };
        let (Some(panel), Some(window)) = (state.active.borrow().upgrade(), state.window.upgrade()) else {
            return false;
        };
        let (ctrl, shift) = (mods.contains(ModifierType::CONTROL_MASK), mods.contains(ModifierType::SHIFT_MASK));
        match key {
            Key::a | Key::A if ctrl && shift => select_shown(&panel, false),
            Key::a if ctrl => select_shown(&panel, true),
            Key::c if ctrl && crate::window::activate_on_focus(&window, "entry.copy") => (),
            Key::Return if mods.contains(ModifierType::ALT_MASK)
                && crate::window::activate_on_focus(&window, "entry.props") => (),
            _ => return false,
        }
        true
    });
    window.add_controller(keys);
}

fn show(
    ui: &Rc<Ui>,
    proxy: SnapperProxy<'static>,
    config: String,
    snapshots: Vec<Snapshot>,
    selected: Vec<u32>,
) {
    let Some((subvolume, btrfs)) = ui
        .configs
        .borrow()
        .iter()
        .find(|candidate| candidate.name == config)
        .map(|candidate| {
            (
                // Not that of the configuration, which may be another one by now
                PathBuf::from(snapshots.first().map_or("", |s| &*s.subvolume)),
                !candidate.is_lvm(),
            )
        })
    else {
        return;
    };
    let title = tr("Compare");
    let window = adw::Window::builder()
        .title(title)
        .transient_for(&ui.window)
        .modal(true)
        .destroy_with_parent(true)
        .default_width(1100)
        .default_height(740)
        .build();
    window.set_application(ui.window.application().as_ref());
    let header = adw::HeaderBar::new();
    window_controls(&ui.window, &window, &header);
    let add = icon("list-add-symbolic", tr("Add snapshot"));
    let align = gtk::Button::with_label(tr("Match Folder"));
    header.pack_start(&add);
    header.pack_start(&align);
    // Next to the window buttons, for all the explorers
    let refresh = icon("view-refresh-symbolic", tr("Refresh"));
    header.pack_end(&refresh);
    let grid = gtk::Grid::builder()
        .column_homogeneous(true)
        .row_homogeneous(true)
        .column_spacing(8)
        .row_spacing(8)
        .margin_start(8)
        .margin_end(8)
        .margin_top(8)
        .margin_bottom(8)
        .hexpand(true)
        .vexpand(true)
        .build();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&grid));
    window.set_content(Some(&view));

    let comparison = Rc::new(Comparison {
        window: window.downgrade(),
        ui: Rc::downgrade(ui),
        grid,
        add: add.downgrade(),
        align: align.downgrade(),
        proxy,
        config,
        subvolume,
        btrfs,
        snapshots,
        panels: RefCell::default(),
        active: RefCell::default(),
        keyboard: Rc::default(),
    });
    let weak = Rc::downgrade(&comparison);
    refresh.connect_clicked(move |_| {
        if let Some(state) = weak.upgrade() {
            refresh_all(&state);
        }
    });
    window.add_controller(crate::window::context_menu_keys());
    connect_keys(&comparison, &window);
    let state = comparison.clone();
    add.connect_clicked(move |_| {
        if state.panels.borrow().len() >= MAX_PANELS {
            return;
        }
        add_panel(&state, 0);
    });
    let weak = Rc::downgrade(&comparison);
    align.connect_clicked(move |_| {
        let Some(state) = weak.upgrade() else { return };
        let Some(active) = state.active.borrow().upgrade() else {
            return;
        };
        if !active.ready.get() {
            return;
        }
        let path = active.path.borrow().clone();
        for panel in state
            .panels
            .borrow()
            .iter()
            .filter(|panel| !Rc::ptr_eq(panel, &active))
        {
            load_folder(&state, panel, path.clone(), true);
        }
    });
    for number in selected {
        if let Some(index) = comparison
            .snapshots
            .iter()
            .position(|snapshot| snapshot.number == number)
        {
            add_panel(&comparison, index + 1);
        }
    }
    if let Some(panel) = comparison.panels.borrow().first() {
        activate(&comparison, panel);
    }
    window.unmaximize();
    window.present();
}

/// Reads the folder of every explorer again.
fn refresh_all(state: &Rc<Comparison>) {
    for panel in state.panels.borrow().iter() {
        panel.changes.take();
        let path = panel.path.borrow().clone();
        load(state, panel, path);
    }
}

fn activate(state: &Comparison, panel: &Rc<Panel>) {
    if let Some(previous) = state.active.replace(Rc::downgrade(panel)).upgrade() {
        previous.frame.remove_css_class("active-panel");
    }
    panel.frame.add_css_class("active-panel");
    update_align(state, panel);
}

fn update_align(state: &Comparison, panel: &Rc<Panel>) {
    if state
        .active
        .borrow()
        .upgrade()
        .is_some_and(|active| Rc::ptr_eq(&active, panel))
    {
        if let Some(button) = state.align.upgrade() {
            button.set_sensitive(panel.ready.get() && state.panels.borrow().len() > 1);
        }
    }
}

fn panel_position(count: usize, index: usize) -> (i32, i32) {
    let columns = if count == 4 { 2 } else { count };
    ((index % columns) as i32, (index / columns) as i32)
}

fn layout(state: &Comparison) {
    while let Some(child) = state.grid.first_child() {
        state.grid.remove(&child);
    }
    let panels = state.panels.borrow();
    for (index, panel) in panels.iter().enumerate() {
        let (column, row) = panel_position(panels.len(), index);
        state.grid.attach(&panel.frame, column, row, 1, 1);
        panel.remove.set_sensitive(panels.len() > 1);
    }
    if let Some(add) = state.add.upgrade() {
        add.set_sensitive(panels.len() < MAX_PANELS);
    }
    if let Some(align) = state.align.upgrade() {
        align.set_sensitive(
            panels.len() > 1
                && state
                    .active
                    .borrow()
                    .upgrade()
                    .is_some_and(|p| p.ready.get()),
        );
    }
}

/// The current system and all the snapshots, with that one selected.
fn snapshot_selector(state: &Comparison, index: usize) -> gtk::DropDown {
    let labels: Vec<_> = std::iter::once(tr("Current system").to_owned())
        .chain(state.snapshots.iter().map(snapshot_label))
        .collect();
    let labels: Vec<_> = labels.iter().map(String::as_str).collect();
    let selector = gtk::DropDown::from_strings(&labels);
    selector.set_width_request(180);
    selector.set_selected(index as u32);
    selector.set_enable_search(true);
    selector.update_property(&[gtk::accessible::Property::Label(tr("Snapshot to display"))]);
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
            let label = gtk::Label::builder()
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .max_width_chars(30)
                .build();
            item.set_child(Some(&label));
        }
    });
    factory.connect_bind(|_, item| {
        if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
            if let (Some(label), Some(value)) = (
                item.child().and_downcast::<gtk::Label>(),
                item.item().and_downcast::<gtk::StringObject>(),
            ) {
                label.set_label(&value.string());
                label.set_tooltip_text(Some(&value.string()));
            }
        }
    });
    selector.set_factory(Some(&factory));
    selector
}

fn add_panel(state: &Rc<Comparison>, index: usize) {
    let remove = icon("list-remove-symbolic", tr("Remove explorer"));
    remove.add_css_class("remove-explorer");
    let properties = icon("document-properties-symbolic", tr("Properties"));
    properties.set_sensitive(index != 0);
    let search_button = icon("system-search-symbolic", tr("Search (Ctrl+F)"));
    let menu = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .tooltip_text(tr("More Options"))
        .build();
    let selector = snapshot_selector(state, index);
    for button in [&remove, &properties, &search_button] {
        button.add_css_class("flat");
    }
    menu.add_css_class("flat");
    selector.set_margin_start(6);
    selector.set_margin_end(6);
    let controls = gtk::CenterBox::new();
    let left = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    left.append(&remove);
    left.append(&properties);
    controls.set_start_widget(Some(&left));
    controls.set_center_widget(Some(&selector));
    let right = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    right.append(&search_button);
    right.append(&menu);
    controls.set_end_widget(Some(&right));

    let up = icon("go-up-symbolic", tr("Parent folder (Alt+↑)"));
    let all = crate::selection::circle(tr("Select all"));
    all.set_sensitive(false);
    let crumbs = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    let scroll_path = crate::breadcrumbs::scroller(&crumbs);
    let (address, edit) = crate::breadcrumbs::editor();
    let path_bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    path_bar.append(&all);
    path_bar.append(&up);
    path_bar.append(&scroll_path);
    path_bar.append(&address);
    path_bar.append(&edit);
    let search = gtk::SearchEntry::builder().visible(false).build();
    let status = gtk::Label::builder()
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .max_width_chars(36)
        .justify(gtk::Justification::Center)
        .selectable(true)
        .build();
    let list = gtk::ListBox::builder()
        .css_classes(["explorer-files"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    let scroll = gtk::ScrolledWindow::builder()
        .vexpand(true)
        .child(&list)
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
    content.append(&controls);
    content.append(&path_bar);
    content.append(&search);
    content.append(&status);
    let count = crate::selection::counter();
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&scroll));
    overlay.add_overlay(&count);
    content.append(&overlay);
    let frame = gtk::Frame::builder()
        .css_classes(["multicomparison-panel"])
        .hexpand(true)
        .vexpand(true)
        .child(&content)
        .build();
    let panel = Rc::new(Panel {
        frame,
        remove,
        selector,
        address,
        crumbs,
        scroll_path,
        edit,
        up,
        search,
        list,
        status,
        all,
        count,
        updating: Cell::new(false),
        entries: RefCell::default(),
        path: RefCell::default(),
        filter: Cell::default(),
        unchanged: Cell::new(true),
        changes: RefCell::default(),
        ready: Cell::new(false),
        generation: Cell::new(0),
    });
    connect_address(state, &panel);
    connect_selection(state, &panel);
    connect_panel(state, &panel, &properties, &search_button, &menu);
    state.panels.borrow_mut().push(panel.clone());
    layout(state);
    activate(state, &panel);
    load(state, &panel, PathBuf::new());
}

/// Whether the search shows this item. The rows cannot tell until they are on screen.
fn found(panel: &Panel, path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    name.contains(&panel.search.text().to_lowercase())
}

fn selected_paths(panel: &Panel, all: bool) -> Vec<String> {
    panel
        .entries
        .borrow()
        .iter()
        .filter(|(path, check)| found(panel, path) && (all || check.is_active()))
        .map(|(path, _)| canonical(path))
        .collect()
}

/// Selects or deselects what is shown (the search may leave rows out).
fn select_shown(panel: &Panel, active: bool) {
    panel.updating.set(true);
    for (path, check) in panel.entries.borrow().iter() {
        check.set_active(active && found(panel, path));
    }
    panel.updating.set(false);
    update_selection(panel);
}

/// The counter and the circle that selects everything.
fn update_selection(panel: &Panel) {
    let (n, shown) = (selected_paths(panel, false).len(), selected_paths(panel, true).len());
    panel.updating.set(true);
    crate::selection::show_all_state(&panel.all, crate::selection::all_state(n, shown, n));
    panel.updating.set(false);
    panel.count.set_visible(n > 0);
    if n > 0 {
        panel.count.set_label(&crate::trnf!("{n} item selected", "{n} items selected", n, n = n));
    }
}

fn connect_selection(state: &Rc<Comparison>, panel: &Rc<Panel>) {
    let target = Rc::downgrade(panel);
    panel.all.connect_toggled(move |_| {
        let Some(panel) = target.upgrade().filter(|p| !p.updating.get()) else {
            return;
        };
        let pending = selected_paths(&panel, false).len() < selected_paths(&panel, true).len();
        select_shown(&panel, pending);
    });
    // The empty space of the list
    let (weak, target) = (Rc::downgrade(state), Rc::downgrade(panel));
    let Some(area) = panel.list.ancestor(gtk::ScrolledWindow::static_type()) else { return };
    crate::window::attach_context_menu(&area, move || {
        let menu = gio::Menu::new();
        let (Some(_), Some(panel)) = (weak.upgrade(), target.upgrade()) else { return menu };
        match selected_paths(&panel, false).len() {
            0 if panel.entries.borrow().is_empty() => menu,
            0 => crate::window::select_items("explorer", 0),
            n => selection_menu(n),
        }
    });
}

/// The explorer that is being used is the active one.
fn connect_activation(state: &Rc<Comparison>, panel: &Rc<Panel>) {
    // Any button: the context menu is also that of the explorer clicked
    let gesture = gtk::GestureClick::builder().button(0).build();
    gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
    let (weak, target) = (Rc::downgrade(state), Rc::downgrade(panel));
    gesture.connect_pressed(move |_, _, _, _| {
        if let (Some(state), Some(panel)) = (weak.upgrade(), target.upgrade()) {
            activate(&state, &panel);
        }
    });
    panel.frame.add_controller(gesture);

    let focus = gtk::EventControllerFocus::new();
    let (weak, target) = (Rc::downgrade(state), Rc::downgrade(panel));
    focus.connect_enter(move |_| {
        // GTK also moves the focus when the widget that had it goes away
        // (opening a folder, closing a menu): that does not change explorer
        if let (Some(state), Some(panel)) = (weak.upgrade(), target.upgrade()) {
            if state.keyboard.get() {
                activate(&state, &panel);
            }
        }
    });
    panel.frame.add_controller(focus);
}

fn connect_search(panel: &Rc<Panel>, search_button: &gtk::Button) {
    let entry = panel.search.downgrade();
    search_button.connect_clicked(move |_| {
        if let Some(entry) = entry.upgrade() {
            entry.set_visible(!entry.is_visible());
            if entry.is_visible() {
                entry.grab_focus();
            } else {
                entry.set_text("");
            }
        }
    });
    let list = panel.list.downgrade();
    let target = Rc::downgrade(panel);
    panel.search.connect_search_changed(move |_| {
        if let Some(panel) = target.upgrade() {
            select_shown(&panel, false);
        }
        if let Some(list) = list.upgrade() {
            list.invalidate_filter();
        }
        if let Some(panel) = target.upgrade() {
            update_selection(&panel);
        }
    });
    let entry = panel.search.downgrade();
    panel.list.set_filter_func(move |row| {
        let Some(entry) = entry.upgrade() else {
            return true;
        };
        row.downcast_ref::<adw::ActionRow>().is_some_and(|row| {
            row.title()
                .to_lowercase()
                .contains(&entry.text().to_lowercase())
        })
    });
}

fn connect_panel(
    state: &Rc<Comparison>,
    panel: &Rc<Panel>,
    properties: &gtk::Button,
    search_button: &gtk::Button,
    menu: &gtk::MenuButton,
) {
    connect_activation(state, panel);

    let (weak, target) = (Rc::downgrade(state), Rc::downgrade(panel));
    panel.remove.connect_clicked(move |_| {
        let (Some(state), Some(panel)) = (weak.upgrade(), target.upgrade()) else {
            return;
        };
        if state.panels.borrow().len() <= 1 {
            return;
        }
        state
            .panels
            .borrow_mut()
            .retain(|other| !Rc::ptr_eq(other, &panel));
        if state
            .active
            .borrow()
            .upgrade()
            .is_some_and(|active| Rc::ptr_eq(&active, &panel))
        {
            // Drop the borrow before changing the active panel.
            activate(&state, &state.panels.borrow()[0]);
        }
        layout(&state);
    });

    let (weak, target) = (Rc::downgrade(state), Rc::downgrade(panel));
    let properties_button = properties.downgrade();
    panel.selector.connect_selected_notify(move |selector| {
        if let Some(button) = properties_button.upgrade() {
            button.set_sensitive(selector.selected() != 0);
        }
        if let (Some(state), Some(panel)) = (weak.upgrade(), target.upgrade()) {
            activate(&state, &panel);
            load(&state, &panel, PathBuf::new());
        }
    });
    let (weak, target) = (Rc::downgrade(state), Rc::downgrade(panel));
    panel.up.connect_clicked(move |_| {
        let (Some(state), Some(panel)) = (weak.upgrade(), target.upgrade()) else {
            return;
        };
        let parent = panel.path.borrow().parent().map(Path::to_path_buf);
        if let Some(path) = parent {
            load(&state, &panel, path);
        }
    });

    connect_search(panel, search_button);

    let (weak, target) = (Rc::downgrade(state), Rc::downgrade(panel));
    properties.connect_clicked(move |_| {
        let (Some(state), Some(panel)) = (weak.upgrade(), target.upgrade()) else {
            return;
        };
        let Some(window) = state.window.upgrade() else {
            return;
        };
        let Some(snapshot) = panel
            .selector
            .selected()
            .checked_sub(1)
            .and_then(|index| state.snapshots.get(index as usize))
        else {
            return;
        };
        let Some(ui) = state.ui.upgrade() else { return };
        crate::settings::snapshot_properties_dialog_for(
            &ui,
            &window,
            &state.config,
            snapshot,
            &None,
        );
    });

    // On the whole explorer: the menus of its rows use them too
    let actions = extra_actions(state, panel);
    panel.frame.insert_action_group("explorer", Some(&actions));
    // Made each time it opens: some options are only for the root
    let target = Rc::downgrade(panel);
    menu.set_create_popup_func(move |button| {
        if let Some(panel) = target.upgrade() {
            let root = panel.path.borrow().as_os_str().is_empty();
            button.set_popover(Some(&crate::menu::popover(&explorer_menu(root))));
        }
    });
}

fn load(state: &Rc<Comparison>, panel: &Rc<Panel>, path: PathBuf) {
    load_folder(state, panel, path, false);
}

fn match_failure(number: u32, path: &Path, reason: &str) -> String {
    let target = if number == 0 {
        tr("Current system").to_owned()
    } else {
        format!("#{number}")
    };
    let folder = Path::new("/").join(path);
    format!(
        "{}\n{target} · {}\n{reason}",
        tr("Could not match folders"),
        folder.display()
    )
}

/// Something shown in an explorer.
struct Item {
    name: OsString,
    kind: Kind,
    class: Option<Class>,
    /// What changed inside a folder
    summary: String,
    /// Not in the snapshot: created later
    missing: bool,
}

impl Item {
    fn plain((name, kind): (OsString, Kind)) -> Self {
        Self { name, kind, class: None, summary: String::new(), missing: false }
    }
}

/// Leaves what changed from the snapshot to the current system (`subvolume`), and adds what
/// was created later, which the snapshot does not have. It reads the disk.
fn only_changes(
    entries: Vec<(OsString, Kind)>, tree: &Tree, subvolume: &Path, path: &Path, filter: Option<Class>,
) -> Vec<Item> {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let Some(folder) = tree.find(&canonical(path)) else { return Vec::new() };
    let mut kinds: std::collections::HashMap<OsString, Kind> = entries.into_iter().collect();
    let mut items: Vec<Item> = tree.node(folder).children.iter()
        .filter(|(_, i)| tree.matches(**i, filter))
        .map(|(name, i)| {
            let node = tree.node(*i);
            let name = OsString::from_vec(crate::changes::unescape(name));
            let found = kinds.remove(&name);
            let kind = found.unwrap_or_else(|| {
                let now = subvolume.join(path).join(OsStr::from_bytes(name.as_bytes()));
                if !node.children.is_empty() || now.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                    Kind::Directory
                } else {
                    Kind::File
                }
            });
            let summary = if node.children.is_empty() { String::new() } else { node.counts.summary() };
            Item { name, kind, class: node.status.map(Class::of), summary, missing: found.is_none() }
        })
        .collect();
    items.sort_by(|a, b| b.kind.is_dir().cmp(&a.kind.is_dir()).then_with(|| a.name.cmp(&b.name)));
    items
}

/// What an explorer has to read for a folder of a snapshot.
struct Wanted {
    number: u32,
    config: String,
    shown: snapper::Shown,
    subvolume: PathBuf,
    btrfs: bool,
    filter: Option<Class>,
    /// Only what changed is listed
    filtering: bool,
    /// The comparison, if it was already read
    known: Option<Arc<Tree>>,
}

impl Wanted {
    /// The items, and the comparison if it had to be read.
    async fn read(&self, proxy: &SnapperProxy<'static>, path: &Path) -> (Result<Vec<Item>, String>, Option<Arc<Tree>>) {
        let Wanted { number, config, shown, subvolume, btrfs, filter, filtering, known } = self;
        let entries = read_snapshot(proxy, config, shown, *btrfs, *number, path.to_owned()).await;
        let mut read = None;
        let tree = match (*filtering, known) {
            (false, _) => Ok(None),
            (true, Some(tree)) => Ok(Some(tree.clone())),
            (true, None) => snapper::compare(proxy, config, shown, [*number, 0], |_| {}).await
                .map(|tree| Some(Arc::new(tree))).map_err(|e| snapper::describe_error(&e)),
        };
        let absent = || tr("This folder does not exist in this snapshot").to_owned();
        let result = match (entries, tree) {
            (Err(e), _) | (_, Err(e)) => Err(e),
            (Ok(entries), Ok(None)) => entries.map(|e| e.into_iter().map(Item::plain).collect()).ok_or_else(absent),
            (Ok(entries), Ok(Some(tree))) => {
                read = Some(tree.clone());
                // It may have been created later. Not if it could not be read for another reason:
                // everything would look new
                let created = || tree.find(&canonical(path)).and_then(|i| tree.node(i).status)
                    .is_some_and(|s| s & snapper::CREATED != 0);
                match entries.or_else(|| created().then(Vec::new)) {
                    Some(entries) => {
                        let filter = *filter;
                        let (subvolume, path) = (subvolume.clone(), path.to_owned());
                        gio::spawn_blocking(move || only_changes(entries, &tree, &subvolume, &path, filter)).await
                            .map_err(|_| tr("Could not read the snapshot").to_owned())
                    }
                    None => Err(absent()),
                }
            }
        };
        (result, read)
    }
}

/// The explorer is emptied and its path bar is that of the new folder. Gives the number of this load.
fn start_loading(state: &Rc<Comparison>, panel: &Rc<Panel>, path: &Path) -> u64 {
    let generation = panel.generation.get() + 1;
    panel.generation.set(generation);
    panel.path.replace(path.to_owned());
    panel.edit.set_active(false);
    while let Some(child) = panel.crumbs.first_child() {
        panel.crumbs.remove(&child);
    }
    let (weak, target) = (Rc::downgrade(state), Rc::downgrade(panel));
    crate::breadcrumbs::append(&panel.crumbs, &canonical(path), move |dest| {
        if let (Some(state), Some(panel)) = (weak.upgrade(), target.upgrade()) {
            if let Some(path) = edited_path(Path::new(""), dest) {
                load(&state, &panel, path);
            }
        }
    });
    let adj = panel.scroll_path.hadjustment();
    adj.set_value(adj.upper());
    panel.up.set_sensitive(!path.as_os_str().is_empty());
    panel.entries.borrow_mut().clear();
    update_selection(panel);
    generation
}

/// The row of an item of that folder of the snapshot `number`.
fn item_row(state: &Rc<Comparison>, panel: &Rc<Panel>, number: u32, path: &Path, item: Item) -> adw::ActionRow {
    let Item { name, kind, class, summary, missing } = item;
    let directory = kind.is_dir();
    // What the snapshot does not have is opened from the current system
    let from = if missing { 0 } else { number };
    let display = name.to_string_lossy();
    let row = adw::ActionRow::builder()
        .title(display.as_ref())
        .subtitle(&summary)
        .use_markup(false)
        .activatable(directory || kind.is_file())
        .build();
    row.add_prefix(&gtk::Image::from_icon_name(if directory {
        "folder-symbolic"
    } else {
        "text-x-generic-symbolic"
    }));
    if directory {
        let path = path.join(&name);
        let (weak, target) = (Rc::downgrade(state), Rc::downgrade(panel));
        row.connect_activated(move |_| {
            if let (Some(state), Some(panel)) = (weak.upgrade(), target.upgrade()) {
                activate(&state, &panel);
                load(&state, &panel, path.clone());
            }
        });
    }
    if kind.is_file() {
        let path = path.join(&name);
        let (weak, target) = (Rc::downgrade(state), Rc::downgrade(panel));
        row.connect_activated(move |_| {
            if let (Some(state), Some(panel)) = (weak.upgrade(), target.upgrade()) {
                open_file(&state, &panel, from, &path, false);
            }
        });
    }
    let check = crate::selection::circle(&crate::trf!("Select {arg0}", arg0 = display));
    if number != 0 {
        check.set_tooltip_text(Some(tr("Select")));
        let target = Rc::downgrade(panel);
        check.connect_toggled(move |_| {
            if let Some(panel) = target.upgrade().filter(|p| !p.updating.get()) {
                update_selection(&panel);
            }
        });
        panel.entries.borrow_mut().push((path.join(&name), check.clone()));
    } else {
        // Nothing to restore in the current system
        check.set_sensitive(false);
    }
    row.add_prefix(&check);
    if let Some(class) = class {
        row.add_suffix(&gtk::Label::builder().label(class.label()).css_classes(["caption-heading", class.css()]).build());
    }
    entry_menu(state, panel, &row, number, from, path.join(&name), directory);
    row
}

fn load_folder(state: &Rc<Comparison>, panel: &Rc<Panel>, path: PathBuf, matching: bool) {
    let number = match panel.selector.selected() {
        0 => 0,
        index => {
            let Some(snapshot) = state.snapshots.get(index as usize - 1) else {
                return;
            };
            snapshot.number
        }
    };
    let generation = start_loading(state, panel, &path);
    // The focus stays in this explorer: it goes back to the list once it is filled
    let window = state.window.upgrade();
    let focused = window.as_ref().and_then(gtk::prelude::GtkWindowExt::focus)
        .is_some_and(|w| w.is_ancestor(&panel.frame));
    if focused {
        if let Some(window) = &window {
            gtk::prelude::GtkWindowExt::set_focus(window, gtk::Widget::NONE);
        }
    }
    panel.list.remove_all();
    panel.ready.set(false);
    update_align(state, panel);
    panel.status.remove_css_class("error");
    panel.status.set_label(tr("Loading…"));
    panel.status.set_visible(true);

    let (weak, target) = (Rc::downgrade(state), Rc::downgrade(panel));
    // Only for snapshots: the current system is what they are compared with
    let filter = panel.filter.get();
    let filtering = number != 0 && (filter.is_some() || !panel.unchanged.get());
    let wanted = Wanted {
        number,
        config: state.config.clone(),
        shown: state.shown(),
        subvolume: state.subvolume.clone(),
        btrfs: state.btrfs,
        filter,
        filtering,
        known: panel.changes.borrow().as_ref().filter(|(n, _)| *n == number).map(|(_, tree)| tree.clone()),
    };
    let proxy = state.proxy.clone();
    glib::spawn_future_local(async move {
        let (result, read) = wanted.read(&proxy, &path).await;
        let (Some(state), Some(panel)) = (weak.upgrade(), target.upgrade()) else {
            return;
        };
        if panel.generation.get() != generation {
            return;
        }
        if let Some(tree) = read {
            panel.changes.replace(Some((number, tree)));
        }
        panel.ready.set(result.is_ok());
        update_align(&state, &panel);
        match result {
            Ok(entries) if entries.is_empty() => {
                panel.status.set_label(if filtering { tr("No changes") } else { tr("Empty folder") })
            }
            Ok(entries) => {
                panel.status.set_visible(false);
                let mut batch = std::time::Instant::now();
                for item in entries {
                    if batch.elapsed().as_millis() >= 8 {
                        glib::timeout_future(std::time::Duration::from_millis(1)).await;
                        if panel.generation.get() != generation {
                            return;
                        }
                        batch = std::time::Instant::now();
                    }
                    panel.list.append(&item_row(&state, &panel, number, &path, item));
                }
                update_selection(&panel);
            }
            Err(error) => {
                panel.status.add_css_class("error");
                let message = if matching {
                    match_failure(number, &path, &error)
                } else {
                    error
                };
                panel.status.set_label(&message);
            }
        }
        // Unless the user has moved it meanwhile
        let free = state.window.upgrade().is_some_and(|w| gtk::prelude::GtkWindowExt::focus(&w).is_none());
        if focused && free {
            match panel.list.row_at_index(0) {
                Some(row) => row.grab_focus(),
                None => panel.edit.grab_focus(),
            };
        }
    });
}

fn connect_address(state: &Rc<Comparison>, panel: &Rc<Panel>) {
    let target = Rc::downgrade(panel);
    panel.edit.connect_toggled(move |button| {
        let Some(panel) = target.upgrade() else {
            return;
        };
        let editing = button.is_active();
        panel.scroll_path.set_visible(!editing);
        panel.address.set_visible(editing);
        if editing {
            panel.address.set_text(&canonical(&panel.path.borrow()));
            panel.address.grab_focus();
            panel.address.select_region(0, -1);
        }
    });
    let (weak, target) = (Rc::downgrade(state), Rc::downgrade(panel));
    panel.address.connect_activate(move |entry| {
        let (Some(state), Some(panel)) = (weak.upgrade(), target.upgrade()) else {
            return;
        };
        let path = edited_path(&panel.path.borrow(), &entry.text());
        if let Some(path) = path {
            panel.search.set_text("");
            load(&state, &panel, path);
            panel.edit.grab_focus();
        } else {
            entry.add_css_class("error");
        }
    });
}

impl Comparison {
    /// What this window shows
    fn shown(&self) -> snapper::Shown {
        snapper::Shown::new(&self.subvolume.to_string_lossy(), !self.btrfs, self.snapshots.iter().cloned())
    }
}

fn selected_snapshot<'a>(state: &'a Comparison, panel: &Panel) -> Option<&'a Snapshot> {
    state
        .snapshots
        .get(panel.selector.selected().checked_sub(1)? as usize)
}

fn detail(state: &Rc<Comparison>, panel: &Panel, action: ExplorerAction) {
    let (Some(ui), Some(window), Some(snapshot)) = (
        state.ui.upgrade(),
        state.window.upgrade(),
        selected_snapshot(state, panel),
    ) else {
        return;
    };
    let folder = canonical(&panel.path.borrow());
    let origin = ui.content_nav.visible_page();
    crate::browser::push_detail_at(&ui, &state.config, snapshot, &None, Some((folder, action)));
    let Some(page) = ui
        .content_nav
        .visible_page()
        .filter(|p| Some(p) != origin.as_ref())
    else {
        return;
    };
    window.set_visible(false);
    ui.window.present();
    let weak = Rc::downgrade(state);
    let id = Rc::new(Cell::new(None));
    let handler = id.clone();
    let weak_window = window.downgrade();
    id.set(Some(ui.content_nav.connect_popped(move |nav, popped| {
        if popped != &page {
            return;
        }
        if let Some(id) = handler.take() {
            nav.disconnect(id);
        }
        if let (Some(window), Some(state)) = (weak_window.upgrade(), weak.upgrade()) {
            // Another snapshot was opened instead of coming back
            if state.ui.upgrade().is_some_and(|ui| ui.replacing_detail.get()) {
                window.destroy();
                return;
            }
            refresh_all(&state);
            window.present();
        }
    })));
}

fn properties_for(state: &Rc<Comparison>, panel: &Rc<Panel>, number: u32, path: PathBuf) {
    let generation = panel.generation.get();
    let (proxy, config, shown, base, btrfs) = (
        state.proxy.clone(),
        state.config.clone(),
        state.shown(),
        state.subvolume.clone(),
        state.btrfs,
    );
    let (weak, target) = (Rc::downgrade(state), Rc::downgrade(panel));
    glib::spawn_future_local(async move {
        let mounted = number != 0 && !btrfs;
        let result = async {
            let one = shown.only(&[number]).map_err(|e| snapper::describe_error(&e))?;
            one.check(&proxy, &config).await.map_err(|e| snapper::describe_error(&e))?;
            let old = if mounted {
                PathBuf::from(
                    snapper::mount(&proxy, &config, &shown, number, false)
                        .await
                        .map_err(|e| snapper::describe_error(&e))?,
                )
            } else if number != 0 {
                base.join(format!(".snapshots/{number}/snapshot"))
            } else {
                base.clone()
            };
            let label = if number == 0 {
                tr("Current system").to_owned()
            } else {
                format!("#{number}")
            };
            let result = crate::props::explorer_properties(
                [Some(old.join(&path)), Some(base.join(&path))],
                &label,
                (number != 0).then(|| crate::content::Mounts {
                    proxy: proxy.clone(),
                    config: config.clone(),
                    shown: shown.clone(),
                    numbers: vec![number],
                }),
            )
            .await;
            if mounted {
                crate::browser::release(&proxy, &config, vec![number]).await;
            }
            // While the user was asked for the password, it may have been replaced
            one.check(&proxy, &config).await.map_err(|e| snapper::describe_error(&e))?;
            result
        }
        .await;
        let (Some(state), Some(panel)) = (weak.upgrade(), target.upgrade()) else {
            return;
        };
        if panel.generation.get() != generation {
            return;
        }
        let Some(window) = state.window.upgrade() else {
            return;
        };
        match result {
            Ok(dialog) => dialog.present(Some(&window)),
            Err(e) => {
                panel.status.set_label(crate::privileged::display_error(&e));
                panel.status.set_visible(true);
            }
        }
    });
}

fn entry_menu(
    state: &Rc<Comparison>,
    panel: &Rc<Panel>,
    row: &adw::ActionRow,
    number: u32,
    // Where it is opened from
    from: u32,
    path: PathBuf,
    directory: bool,
) {
    let group = gio::SimpleActionGroup::new();
    let mut options = Vec::new();
    for (name, label, icon) in [
        ("props", tr("Properties"), "document-properties-symbolic"),
        (
            "restore",
            if directory {
                tr("Restore everything inside…")
            } else {
                tr("Restore…")
            },
            "edit-undo-symbolic",
        ),
        ("open", tr("Explore in Files"), "folder-symbolic"),
        ("copy", tr("Copy path"), "edit-copy-symbolic"),
    ] {
        if number == 0 && name == "restore" {
            continue;
        }
        options.push((name, label, icon));
        let action = gio::SimpleAction::new(name, None);
        let (weak, target, path) = (Rc::downgrade(state), Rc::downgrade(panel), path.clone());
        let generation = panel.generation.get();
        action.connect_activate(move |_, _| {
            let (Some(state), Some(panel)) = (weak.upgrade(), target.upgrade()) else {
                return;
            };
            if panel.generation.get() != generation {
                return;
            }
            match name {
                "props" => properties_for(&state, &panel, number, path.clone()),
                "restore" => detail(
                    &state,
                    &panel,
                    ExplorerAction::Restore(vec![canonical(&path)], None),
                ),
                "open" => open_file(&state, &panel, from, &path, !directory),
                _ => panel
                    .frame
                    .clipboard()
                    .set_text(&crate::changes::display(&canonical(&path))),
            }
        });
        group.add_action(&action);
    }
    row.insert_action_group("entry", Some(&group));
    let target = Rc::downgrade(panel);
    crate::window::attach_context_menu(row, move || {
        let menu = gio::Menu::new();
        let Some(panel) = target.upgrade() else { return menu };
        let entries = panel.entries.borrow();
        let n = entries.iter().filter(|(_, c)| c.is_active()).count();
        // On one of several selected items, the menu is for all of them
        if n > 1 && entries.iter().any(|(p, c)| *p == path && c.is_active()) {
            return selection_menu(n);
        }
        let (item, files) = (gio::Menu::new(), gio::Menu::new());
        for (name, label, icon) in &options {
            let section = if matches!(*name, "open" | "copy") { &files } else { &item };
            crate::menu::append(section, label, &format!("entry.{name}"), icon);
        }
        menu.append_section(None, &item);
        menu.append_section(None, &files);
        if !entries.is_empty() {
            menu.append_section(None, &crate::window::select_items("explorer", n));
        }
        menu
    });
}

/// Menu for the items selected in an explorer.
fn selection_menu(n: usize) -> gio::Menu {
    let menu = gio::Menu::new();
    let actions = gio::Menu::new();
    crate::menu::append(&actions, &crate::trnf!("Restore {n} item…", "Restore {n} items…", n, n = n), "explorer.restore-selected", "edit-undo-symbolic");
    let copy = if n == 1 { tr("Copy path") } else { tr("Copy paths") };
    crate::menu::append(&actions, copy, "explorer.copy-selected", "edit-copy-symbolic");
    menu.append_section(None, &actions);
    menu.append_section(None, &crate::window::select_items("explorer", n));
    menu
}

/// The ⋮ menu, like that of the main window. `root`: the folder shown is
/// that of the snapshot.
fn explorer_menu(root: bool) -> gio::Menu {
    let menu = gio::Menu::new();
    let section = |items: &[(&str, &str, &str)]| {
        let section = gio::Menu::new();
        for (name, label, icon) in items {
            crate::menu::append(&section, label, &format!("explorer.{name}"), icon);
        }
        section
    };
    if root {
        menu.append_section(None, &section(&[
            ("folder-props", tr("Properties of this folder"), "document-properties-symbolic"),
            ("open", tr("Explore in Files"), "folder-symbolic"),
        ]));
    }
    let changes = gio::Menu::new();
    crate::menu::append_filters(&changes, "explorer.filter");
    changes.append(Some(tr("Show unchanged files")), Some("explorer.show-unchanged"));
    menu.append_section(Some(tr("Show")), &changes);
    menu.append_section(None, &section(&[
        ("restore", tr("Restore items shown…"), "edit-undo-symbolic"),
        ("restore-all", &crate::window::rollback_label(), "edit-undo-symbolic"),
        ("delete", tr("Delete snapshot…"), "user-trash-symbolic"),
    ]));
    menu
}

fn extra_actions(state: &Rc<Comparison>, panel: &Rc<Panel>) -> gio::SimpleActionGroup {
    let actions = gio::SimpleActionGroup::new();
    for name in [
        "folder-props", "open", "filter", "show-unchanged", "restore", "restore-all", "delete",
        "all", "none", "restore-selected", "copy-selected",
    ] {
        let action = match name {
            "filter" => gio::SimpleAction::new_stateful(name, Some(glib::VariantTy::STRING), &"all".to_variant()),
            "show-unchanged" => gio::SimpleAction::new_stateful(name, None, &panel.unchanged.get().to_variant()),
            _ => gio::SimpleAction::new(name, None),
        };
        // The others compare a snapshot, or need one
        if !matches!(name, "folder-props" | "open") {
            action.set_enabled(panel.selector.selected() != 0);
            let weak = action.downgrade();
            panel.selector.connect_selected_notify(move |s| {
                if let Some(a) = weak.upgrade() {
                    a.set_enabled(s.selected() != 0)
                }
            });
        }
        let (weak, target) = (Rc::downgrade(state), Rc::downgrade(panel));
        action.connect_activate(move |action, value| {
            let (Some(state), Some(panel)) = (weak.upgrade(), target.upgrade()) else {
                return;
            };
            let number = selected_snapshot(&state, &panel).map_or(0, |s| s.number);
            let path = panel.path.borrow().clone();
            match name {
                "folder-props" => properties_for(&state, &panel, number, path),
                "open" => open_file(&state, &panel, number, &path, false),
                "show-unchanged" => {
                    panel.unchanged.set(!panel.unchanged.get());
                    action.set_state(&panel.unchanged.get().to_variant());
                    load(&state, &panel, path);
                }
                "filter" => {
                    let Some(id) = value else { return };
                    action.set_state(id);
                    panel.filter.set(id.str().and_then(Class::from_id));
                    load(&state, &panel, path);
                }
                "all" => select_shown(&panel, true),
                "none" => select_shown(&panel, false),
                "copy-selected" => {
                    let paths: Vec<_> = selected_paths(&panel, false).iter().map(|p| crate::changes::display(p)).collect();
                    panel.frame.clipboard().set_text(&paths.join("\n"));
                }
                "restore" | "restore-selected" => {
                    let paths = selected_paths(&panel, name == "restore");
                    if !paths.is_empty() {
                        let filter = if name == "restore" { panel.filter.get() } else { None };
                        detail(&state, &panel, ExplorerAction::Restore(paths, filter));
                    }
                }
                _ => detail(&state, &panel, ExplorerAction::Action(name)),
            }
        });
        actions.add_action(&action);
    }
    actions
}

fn open_file(state: &Comparison, panel: &Panel, number: u32, path: &Path, containing: bool) {
    let Some(window) = state.window.upgrade() else {
        return;
    };
    let status = panel.status.downgrade();
    let failed = move |error: &str| if let Some(status) = status.upgrade() {
        status.set_label(error);
        status.set_visible(true);
    };
    if number != 0 {
        use std::os::unix::ffi::OsStrExt;
        if let Some(ui) = state.ui.upgrade() {
            let path = crate::changes::escape(Path::new("/").join(path).as_os_str().as_bytes());
            let how = if containing { crate::browser::Launch::Containing } else { crate::browser::Launch::Open };
            crate::window::launch_in_snapshot_for(&ui, window.upcast_ref(), &state.config, &state.shown(), (number, &path), how, failed);
        }
        return;
    }
    let file = gio::File::for_path(state.subvolume.join(path));
    let window = window.downgrade();
    glib::spawn_future_local(async move {
        let Some(window) = window.upgrade() else {
            return;
        };
        let launcher = gtk::FileLauncher::new(Some(&file));
        let result = if containing {
            launcher.open_containing_folder_future(Some(&window)).await
        } else {
            launcher.launch_future(Some(&window)).await
        };
        if let Err(error) = result {
            failed(&error.to_string());
        }
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Directory,
    File,
    Other,
}
impl Kind {
    fn is_dir(self) -> bool {
        self == Self::Directory
    }
    fn is_file(self) -> bool {
        self == Self::File
    }
}

async fn privileged_directory(path: &Path) -> Result<Option<Vec<(OsString, Kind)>>, String> {
    use std::os::unix::ffi::OsStringExt;
    let mut entries = Vec::new();
    let answer = crate::admin::request("directory", &[path], |line| {
        if let Some((&tag, name)) = line.split_first() {
            if name.is_empty() || name.contains(&b'/') || matches!(name, b"." | b"..") {
                return;
            }
            let kind = match tag {
                b'd' => Kind::Directory,
                b'f' => Kind::File,
                _ => Kind::Other,
            };
            entries.push((OsString::from_vec(name.to_vec()), kind));
        }
    })
    .await;
    match answer {
        // ENOENT
        Err(e) if e.starts_with("[Errno 2]") => return Ok(None),
        Err(e) => return Err(crate::privileged::display_error(&e).to_owned()),
        Ok(_) => {}
    }
    entries.sort_by(|a, b| b.1.is_dir().cmp(&a.1.is_dir()).then_with(|| a.0.cmp(&b.0)));
    Ok(Some(entries))
}

/// The contents of a folder. `None`: the snapshot does not have it.
async fn read_snapshot(
    proxy: &SnapperProxy<'static>,
    config: &str,
    shown: &snapper::Shown,
    btrfs: bool,
    number: u32,
    path: PathBuf,
) -> Result<Option<Vec<(OsString, Kind)>>, String> {
    let needs_mount = number != 0 && !btrfs;
    let base = if !needs_mount {
        PathBuf::from(&shown.subvolume)
    } else {
        PathBuf::from(
            snapper::mount(proxy, config, shown, number, false)
                .await
                .map_err(|error| snapper::describe_error(&error))?,
        )
    };
    let actual = if btrfs && number != 0 {
        base.join(format!(".snapshots/{number}/snapshot"))
            .join(&path)
    } else {
        base.join(&path)
    };
    let result = gio::spawn_blocking(move || {
        if btrfs && number != 0 {
            read_btrfs_folder(&base, number, &path)
        } else {
            read_folder(&base, &path)
        }
    })
    .await;
    let result = match result {
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            privileged_directory(&actual).await
        }
        Ok(Ok(entries)) => Ok(Some(entries)),
        Ok(Err(error)) if number != 0 && error.kind() == std::io::ErrorKind::NotFound => {
            Ok(None)
        }
        Ok(Err(error)) => Err(crate::trf!("Could not open folder: {error}", error = error)),
        Err(_) => Err(tr("Could not read the snapshot").to_owned()),
    };
    if needs_mount {
        crate::browser::release(proxy, config, vec![number]).await;
    }
    // On Btrfs it was read by its number: it may be that of another one by now
    let same = async { shown.only(&[number])?.check(proxy, config).await };
    same.await.map_err(|e| snapper::describe_error(&e))?;
    result
}

fn read_btrfs_folder(
    base: &Path,
    number: u32,
    path: &Path,
) -> std::io::Result<Vec<(OsString, Kind)>> {
    if path.is_absolute() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let relative = PathBuf::from(format!(".snapshots/{number}/snapshot")).join(path);
    read_folder(base, &relative)
}

fn read_folder(base: &Path, path: &Path) -> std::io::Result<Vec<(OsString, Kind)>> {
    // Refuse symlink components, including when matching a folder from another snapshot.
    if !base.is_absolute() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let mut folder = base.to_owned();
    for component in path.components() {
        let std::path::Component::Normal(name) = component else {
            return Err(std::io::ErrorKind::InvalidInput.into());
        };
        folder.push(name);
        if !folder.symlink_metadata()?.is_dir() {
            return Err(std::io::ErrorKind::NotFound.into());
        }
    }
    let mut entries = std::fs::read_dir(folder)?
        .map(|entry| {
            let entry = entry?;
            let kind = entry.file_type()?;
            Ok((
                entry.file_name(),
                if kind.is_dir() {
                    Kind::Directory
                } else if kind.is_file() {
                    Kind::File
                } else {
                    Kind::Other
                },
            ))
        })
        .collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by(|(left, left_dir), (right, right_dir)| {
        right_dir
            .is_dir()
            .cmp(&left_dir.is_dir())
            .then_with(|| left.cmp(right))
    });
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;

    #[test]
    fn address_stays_inside_the_panel_root() {
        let base = Path::new("one/two");
        assert_eq!(
            edited_path(base, "/abc//./def").unwrap(),
            Path::new("abc/def")
        );
        assert_eq!(
            edited_path(base, "../three").unwrap(),
            Path::new("one/three")
        );
        assert_eq!(edited_path(base, "../../../../").unwrap(), Path::new(""));
        assert_eq!(edited_path(base, r"/a/\x2e\x2e/b").unwrap(), Path::new("b"));
        assert!(edited_path(base, r"/a\x00b").is_none());
        let raw = PathBuf::from(OsString::from_vec(b"foo/\\x41/\xff".to_vec()));
        assert_eq!(edited_path(base, &canonical(&raw)).unwrap(), raw);
    }

    #[test]
    fn failed_match_names_the_destination_and_path() {
        let path = Path::new("one/<two>");
        for n in [0, 42, 43] {
            let message = match_failure(n, path, "reason");
            assert!(message.contains("/one/<two>"));
            assert!(message.ends_with("reason"));
            if n > 0 {
                assert!(message.contains(&format!("#{n}")));
            }
        }
    }

    #[test]
    fn changes_include_what_was_created_later() {
        use crate::snapper::{CREATED, DELETED};
        let mut tree = Tree::new();
        for (path, status) in [("/etc/new", CREATED), ("/etc/gone", DELETED), ("/etc/a", 8), ("/etc/dir/x", 8), ("/other", 8)] {
            tree.insert(path, status);
        }
        let folder = || [("gone", Kind::File), ("a", Kind::File), ("same", Kind::File), ("dir", Kind::Directory)]
            .map(|(n, k)| (OsString::from(n), k)).to_vec();
        let show = |filter| only_changes(folder(), &tree, Path::new("/nonexistent"), Path::new("etc"), filter)
            .into_iter().map(|i| (i.name.into_string().unwrap(), i.missing)).collect::<Vec<_>>();
        let item = |n: &str, missing| (n.to_owned(), missing);
        assert_eq!(show(None), [item("dir", false), item("a", false), item("gone", false), item("new", true)]);
        assert_eq!(show(Some(Class::Created)), [item("new", true)]);
        assert_eq!(show(Some(Class::Modified)), [item("dir", false), item("a", false)]);
        assert!(only_changes(folder(), &tree, Path::new("/nonexistent"), Path::new("usr"), None).is_empty());
    }

    #[test]
    fn only_four_explorers_wrap() {
        for count in 1..=3 {
            for i in 0..count {
                assert_eq!(panel_position(count, i), (i as i32, 0));
            }
        }
        assert_eq!(
            [0, 1, 2, 3].map(|i| panel_position(4, i)),
            [(0, 0), (1, 0), (0, 1), (1, 1)]
        );
    }

    #[test]
    fn folder_listing_preserves_names_and_stays_inside_snapshot() {
        let root =
            std::env::temp_dir().join(format!("checkpoints-multicompare-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        struct RemoveDirectory(PathBuf);
        impl Drop for RemoveDirectory {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = RemoveDirectory(root.clone());

        std::fs::create_dir(root.join("folder")).unwrap();
        let raw_name = OsString::from_vec(b"file-\xff".to_vec());
        std::fs::write(root.join("folder").join(&raw_name), b"").unwrap();
        std::os::unix::fs::symlink("folder", root.join("link")).unwrap();

        let entries = read_folder(&root, Path::new("")).unwrap();
        assert_eq!(entries[0].0, "folder");
        assert!(entries[0].1.is_dir());
        assert_eq!(entries[1].0, "link");
        assert!(!entries[1].1.is_dir());
        assert_eq!(
            read_folder(&root, Path::new("folder")).unwrap()[0].0,
            raw_name
        );
        for path in ["missing", "link"] {
            assert_eq!(
                read_folder(&root, Path::new(path)).unwrap_err().kind(),
                std::io::ErrorKind::NotFound
            );
        }
        assert_eq!(
            read_folder(&root, Path::new("..")).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
        let snapshot = root.join("folder/.snapshots/42/snapshot");
        std::fs::create_dir_all(snapshot.join("folder")).unwrap();
        assert_eq!(
            read_btrfs_folder(&root.join("folder"), 42, Path::new("")).unwrap()[0].0,
            "folder"
        );
        assert!(read_btrfs_folder(&root.join("folder"), 42, Path::new("/")).is_err());
        assert!(read_btrfs_folder(&root.join("folder"), 42, Path::new("..")).is_err());
    }
}
