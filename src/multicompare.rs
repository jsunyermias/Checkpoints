use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::i18n::tr;
use crate::snapper::{self, SnapperProxy, Snapshot};
use crate::window::Ui;

const MAX_PANELS: usize = 4;

struct Panel {
    frame: gtk::Frame,
    remove: gtk::Button,
    selector: gtk::DropDown,
    address: gtk::Label,
    up: gtk::Button,
    search: gtk::SearchEntry,
    list: gtk::ListBox,
    status: gtk::Label,
    path: RefCell<PathBuf>,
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
    snapshots: Vec<Snapshot>,
    panels: RefCell<Vec<Rc<Panel>>>,
    active: RefCell<std::rc::Weak<Panel>>,
}

pub(crate) fn open(ui: &Rc<Ui>, config: &str, selected: Vec<u32>) {
    let Some(proxy) = ui.proxy() else { return };
    let config = config.to_owned();
    let ui = ui.clone();
    glib::spawn_future_local(async move {
        let mut snapshots = match proxy.list_snapshots(&config).await {
            Ok(snapshots) => snapshots,
            Err(error) => return ui.toast(&snapper::describe_error(&error)),
        };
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
    css.load_from_string(".multicomparison-panel { border: 1px solid alpha(currentColor, 0.18); border-radius: 8px; }
                         .multicomparison-panel.active-panel { border-color: @accent_color; }");
    gtk::style_context_add_provider_for_display(
        display,
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

fn show(
    ui: &Rc<Ui>,
    proxy: SnapperProxy<'static>,
    config: String,
    snapshots: Vec<Snapshot>,
    selected: Vec<u32>,
) {
    let Some(subvolume) = ui
        .configs
        .borrow()
        .iter()
        .find(|candidate| candidate.name == config)
        .map(|candidate| PathBuf::from(&candidate.subvolume))
    else {
        return;
    };
    let title = tr("Multi-Comparison");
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
    let add = icon("list-add-symbolic", tr("Add snapshot"));
    let align = gtk::Button::with_label(tr("Match Folder"));
    header.pack_start(&add);
    header.pack_start(&align);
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
        snapshots,
        panels: RefCell::default(),
        active: RefCell::default(),
    });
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
        let path = active.path.borrow().clone();
        for panel in state
            .panels
            .borrow()
            .iter()
            .filter(|panel| !Rc::ptr_eq(panel, &active))
        {
            load(&state, panel, path.clone());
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
    window.present();
}

fn activate(state: &Comparison, panel: &Rc<Panel>) {
    if let Some(previous) = state.active.replace(Rc::downgrade(panel)).upgrade() {
        previous.frame.remove_css_class("active-panel");
    }
    panel.frame.add_css_class("active-panel");
}

fn layout(state: &Comparison) {
    while let Some(child) = state.grid.first_child() {
        state.grid.remove(&child);
    }
    let panels = state.panels.borrow();
    for (index, panel) in panels.iter().enumerate() {
        let span = if panels.len() == 1 || (panels.len() == 3 && index == 2) {
            2
        } else {
            1
        };
        state.grid.attach(
            &panel.frame,
            (index % 2) as i32,
            (index / 2) as i32,
            span,
            1,
        );
        panel.remove.set_sensitive(panels.len() > 1);
    }
    if let Some(add) = state.add.upgrade() {
        add.set_sensitive(panels.len() < MAX_PANELS);
    }
    if let Some(align) = state.align.upgrade() {
        align.set_sensitive(panels.len() > 1);
    }
}

fn add_panel(state: &Rc<Comparison>, index: usize) {
    let remove = icon("list-remove-symbolic", tr("Remove explorer"));
    let properties = icon("document-properties-symbolic", tr("Properties"));
    properties.set_sensitive(index != 0);
    let search_button = icon("system-search-symbolic", tr("Search"));
    let menu = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .tooltip_text(tr("More Options"))
        .build();
    let labels: Vec<_> = std::iter::once(tr("Current system").to_owned())
        .chain(state.snapshots.iter().map(snapshot_label))
        .collect();
    let labels: Vec<_> = labels.iter().map(String::as_str).collect();
    let selector = gtk::DropDown::from_strings(&labels);
    selector.set_selected(index as u32);
    selector.set_enable_search(true);
    selector.update_property(&[gtk::accessible::Property::Label(tr("Snapshot to display"))]);
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
            let label = gtk::Label::builder()
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .max_width_chars(24)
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
    let controls = gtk::CenterBox::new();
    let left = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    left.append(&remove);
    left.append(&properties);
    controls.set_start_widget(Some(&left));
    controls.set_center_widget(Some(&selector));
    let right = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    right.append(&search_button);
    right.append(&menu);
    controls.set_end_widget(Some(&right));

    let up = icon("go-up-symbolic", tr("Parent folder"));
    let address = gtk::Label::builder()
        .ellipsize(gtk::pango::EllipsizeMode::Start)
        .hexpand(true)
        .xalign(0.0)
        .build();
    let path_bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    path_bar.append(&up);
    path_bar.append(&address);
    let search = gtk::SearchEntry::builder().visible(false).build();
    let status = gtk::Label::builder().wrap(true).selectable(true).build();
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .build();
    let scroll = gtk::ScrolledWindow::builder()
        .vexpand(true)
        .child(&list)
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 4);
    content.append(&controls);
    content.append(&path_bar);
    content.append(&search);
    content.append(&status);
    content.append(&scroll);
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
        up,
        search,
        list,
        status,
        path: RefCell::default(),
        generation: Cell::new(0),
    });
    connect_panel(state, &panel, &properties, &search_button, &menu);
    state.panels.borrow_mut().push(panel.clone());
    layout(state);
    activate(state, &panel);
    load(state, &panel, PathBuf::new());
}

fn connect_panel(
    state: &Rc<Comparison>,
    panel: &Rc<Panel>,
    properties: &gtk::Button,
    search_button: &gtk::Button,
    menu: &gtk::MenuButton,
) {
    let gesture = gtk::GestureClick::new();
    gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
    let (weak, target) = (Rc::downgrade(state), Rc::downgrade(panel));
    gesture.connect_pressed(move |_, _, _, _| {
        if let (Some(state), Some(panel)) = (weak.upgrade(), target.upgrade()) {
            activate(&state, &panel);
        }
    });
    panel.frame.add_controller(gesture);

    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let (weak, target) = (Rc::downgrade(state), Rc::downgrade(panel));
    keys.connect_key_pressed(move |_, _, _, _| {
        if let (Some(state), Some(panel)) = (weak.upgrade(), target.upgrade()) {
            activate(&state, &panel);
        }
        glib::Propagation::Proceed
    });
    panel.frame.add_controller(keys);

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
    panel.search.connect_search_changed(move |_| {
        if let Some(list) = list.upgrade() {
            list.invalidate_filter();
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

    let items = gio::Menu::new();
    items.append(Some(tr("Refresh")), Some("explorer.refresh"));
    items.append(Some(tr("Go to Snapshot Root")), Some("explorer.root"));
    let actions = gio::SimpleActionGroup::new();
    for (name, root) in [("refresh", false), ("root", true)] {
        let action = gio::SimpleAction::new(name, None);
        let (weak, target) = (Rc::downgrade(state), Rc::downgrade(panel));
        action.connect_activate(move |_, _| {
            if let (Some(state), Some(panel)) = (weak.upgrade(), target.upgrade()) {
                let path = if root {
                    PathBuf::new()
                } else {
                    panel.path.borrow().clone()
                };
                load(&state, &panel, path);
            }
        });
        actions.add_action(&action);
    }
    menu.insert_action_group("explorer", Some(&actions));
    menu.set_menu_model(Some(&items));
}

fn load(state: &Rc<Comparison>, panel: &Rc<Panel>, path: PathBuf) {
    let number = match panel.selector.selected() {
        0 => 0,
        index => {
            let Some(snapshot) = state.snapshots.get(index as usize - 1) else {
                return;
            };
            snapshot.number
        }
    };
    let generation = panel.generation.get() + 1;
    panel.generation.set(generation);
    panel.path.replace(path.clone());
    let address = Path::new("/").join(&path);
    panel.address.set_label(&address.to_string_lossy());
    panel
        .address
        .set_tooltip_text(Some(&address.to_string_lossy()));
    panel.up.set_sensitive(!path.as_os_str().is_empty());
    panel.list.remove_all();
    panel.status.set_label(tr("Loading…"));
    panel.status.set_visible(true);

    let (weak, target) = (Rc::downgrade(state), Rc::downgrade(panel));
    let (proxy, config, subvolume) = (
        state.proxy.clone(),
        state.config.clone(),
        state.subvolume.clone(),
    );
    glib::spawn_future_local(async move {
        let result = read_snapshot(&proxy, &config, subvolume, number, path.clone()).await;
        let (Some(state), Some(panel)) = (weak.upgrade(), target.upgrade()) else {
            return;
        };
        if panel.generation.get() != generation {
            return;
        }
        match result {
            Ok(entries) if entries.is_empty() => panel.status.set_label(tr("Empty folder")),
            Ok(entries) => {
                panel.status.set_visible(false);
                for (name, kind) in entries {
                    let directory = kind.is_dir();
                    let display = name.to_string_lossy();
                    let row = adw::ActionRow::builder()
                        .title(display.as_ref())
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
                        let (weak, target) = (Rc::downgrade(&state), Rc::downgrade(&panel));
                        row.connect_activated(move |_| {
                            if let (Some(state), Some(panel)) = (weak.upgrade(), target.upgrade()) {
                                activate(&state, &panel);
                                load(&state, &panel, path.clone());
                            }
                        });
                    }
                    if kind.is_file() {
                        let path = path.join(&name);
                        let (weak, target) = (Rc::downgrade(&state), Rc::downgrade(&panel));
                        row.connect_activated(move |_| {
                            if let (Some(state), Some(panel)) = (weak.upgrade(), target.upgrade()) {
                                open_file(&state, &panel, number, &path);
                            }
                        });
                    }
                    panel.list.append(&row);
                }
            }
            Err(error) => panel.status.set_label(&error),
        }
    });
}

fn open_file(state: &Comparison, panel: &Panel, number: u32, path: &Path) {
    let Some(window) = state.window.upgrade() else {
        return;
    };
    if number != 0 {
        use std::os::unix::ffi::OsStrExt;
        if let Some(ui) = state.ui.upgrade() {
            let path = crate::changes::escape(Path::new("/").join(path).as_os_str().as_bytes());
            crate::window::launch_in_snapshot_for(
                &ui,
                window.upcast_ref(),
                &state.config,
                number,
                &path,
                crate::browser::Launch::Open,
            );
        }
        return;
    }
    let file = gio::File::for_path(state.subvolume.join(path));
    let status = panel.status.downgrade();
    let window = window.downgrade();
    glib::spawn_future_local(async move {
        let Some(window) = window.upgrade() else {
            return;
        };
        if let Err(error) = gtk::FileLauncher::new(Some(&file))
            .launch_future(Some(&window))
            .await
        {
            if let Some(status) = status.upgrade() {
                status.set_label(&error.to_string());
                status.set_visible(true);
            }
        }
    });
}

async fn read_snapshot(
    proxy: &SnapperProxy<'static>,
    config: &str,
    subvolume: PathBuf,
    number: u32,
    path: PathBuf,
) -> Result<Vec<(OsString, std::fs::FileType)>, String> {
    let base = if number == 0 {
        subvolume
    } else {
        PathBuf::from(
            proxy
                .mount_snapshot(config, number, false)
                .await
                .map_err(|error| snapper::describe_error(&error))?,
        )
    };
    let result = gio::spawn_blocking(move || read_folder(&base, &path)).await;
    if number != 0 {
        crate::browser::release(proxy, config, vec![number]).await;
    }
    match result {
        Ok(Ok(entries)) => Ok(entries),
        Ok(Err(error)) if number != 0 && error.kind() == std::io::ErrorKind::NotFound => {
            Err(tr("This folder does not exist in this snapshot").to_owned())
        }
        Ok(Err(error)) => Err(crate::trf!("Could not open folder: {error}", error = error)),
        Err(_) => Err(tr("Could not read the snapshot").to_owned()),
    }
}

fn read_folder(base: &Path, path: &Path) -> std::io::Result<Vec<(OsString, std::fs::FileType)>> {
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
            Ok((entry.file_name(), entry.file_type()?))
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
    }
}
