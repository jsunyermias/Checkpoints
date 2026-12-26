//! Icons for one-off actions. Selectors and submenus use GTK's own rows.
use adw::prelude::*;
use gtk::{gio, glib};

// Reserve the same 16 px icon and 8 px spacing in the native rows.
pub const CSS: &str = "
popover.menu.snap-actions button.menuitem,
popover.menu.snap-actions modelbutton {
    padding-left: 12px;
    padding-right: 12px;
}
popover.menu.snap-actions modelbutton > box:first-child {
    min-width: 24px;
}
popover.menu.snap-actions label.title {
    padding-left: 36px;
    padding-right: 36px;
}
/* Button rows in the same weight as the native rows (Adwaita makes buttons bold) */
popover.menu button.menuitem label,
popover.menu label.title.separator {
    font-weight: normal;
}
/* The kinds of change: four buttons that share one row */
popover.menu box.menu-filters { margin: 2px 6px; }
popover.menu box.menu-filters button { min-height: 32px; padding: 0; margin: 0; }
popover.menu togglebutton.menuitem:checked:not(:hover),
popover.menu button.menuitem.toggle:checked:not(:hover) { background: none; }
";

/// Rows built here instead of by GTK: kept in the model by their `custom` name.
const FILTERS: &str = "filters";

pub fn append(section: &gio::Menu, label: &str, action: &str, icon: &str) {
    let item = gio::MenuItem::new(Some(label), Some(action));
    item.set_attribute_value("custom", Some(&action.to_variant()));
    item.set_attribute_value("symbolic-icon", Some(&icon.to_variant()));
    section.append_item(&item);
}

/// One row with the kinds of change as icons: `ACTION` with all, created,
/// modified or deleted as its target.
pub fn append_filters(section: &gio::Menu, action: &str) {
    let item = gio::MenuItem::new(None, None);
    item.set_attribute_value("custom", Some(&FILTERS.to_variant()));
    item.set_attribute_value("filter-action", Some(&action.to_variant()));
    section.append_item(&item);
}

/// A switch whose icon only shows while it is on.
pub fn append_switch(section: &gio::Menu, label: &str, action: &str, icon: &str) {
    let item = gio::MenuItem::new(Some(label), Some(action));
    item.set_attribute_value("custom", Some(&action.to_variant()));
    item.set_attribute_value("switch-icon", Some(&icon.to_variant()));
    section.append_item(&item);
}

fn filter_row(menu: &gtk::PopoverMenu, action: &str) -> gtk::Box {
    use crate::i18n::tr;
    let row = gtk::Box::builder().homogeneous(true).spacing(2).hexpand(true).css_classes(["menu-filters"]).build();
    for (id, label, icon, class) in [
        ("all", tr("All changes"), "view-list-symbolic", None),
        ("created", tr("New only"), "list-add-symbolic", Some("success")),
        ("modified", tr("Modified only"), "document-edit-symbolic", Some("warning")),
        ("deleted", tr("Deleted only"), "list-remove-symbolic", Some("error")),
    ] {
        let image = gtk::Image::from_icon_name(icon);
        if let Some(class) = class {
            image.add_css_class(class);
        }
        // With a stateful action, the button shows the filter in use
        let button = gtk::ToggleButton::builder()
            .child(&image)
            .tooltip_text(label)
            .css_classes(["flat"])
            .build();
        button.set_action_target_value(Some(&id.to_variant()));
        button.set_action_name(Some(action));
        button.update_property(&[gtk::accessible::Property::Label(label)]);
        button.connect_clicked(glib::clone!(#[weak] menu, move |_| menu.popdown()));
        row.append(&button);
    }
    row
}

fn switch_row(menu: &gtk::PopoverMenu, label: &str, action: &str, icon: &str) -> gtk::ToggleButton {
    let image = gtk::Image::from_icon_name(icon);
    image.set_pixel_size(16);
    image.set_opacity(0.0);
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    content.append(&image);
    content.append(&gtk::Label::new(Some(label)));
    let button = gtk::ToggleButton::builder()
        .child(&content)
        .action_name(action)
        .css_classes(["flat", "menuitem"])
        .hexpand(true)
        .build();
    button.update_property(&[gtk::accessible::Property::Label(label)]);
    button.bind_property("active", &image, "opacity")
        .transform_to(|_, on: bool| Some(if on { 1.0f64 } else { 0.0 }))
        .sync_create()
        .build();
    button.connect_clicked(glib::clone!(#[weak] menu, move |_| menu.popdown()));
    button
}

pub fn popover(model: &gio::Menu) -> gtk::PopoverMenu {
    let menu = gtk::PopoverMenu::from_model(Some(model));
    add_icons(&menu, model.upcast_ref());
    menu
}

fn add_icons(menu: &gtk::PopoverMenu, model: &gio::MenuModel) {
    for index in 0..model.n_items() {
        if let Some(section) = model.item_link(index, "section") {
            add_icons(menu, &section);
            continue;
        }
        let attr = |name| {
            model
                .item_attribute_value(index, name, None)?
                .get::<String>()
        };
        if let Some(action) = attr("filter-action") {
            menu.add_css_class("snap-actions");
            menu.add_child(&filter_row(menu, &action), FILTERS);
            continue;
        }
        if let (Some(action), Some(label), Some(icon)) = (attr("custom"), attr("label"), attr("switch-icon")) {
            menu.add_css_class("snap-actions");
            menu.add_child(&switch_row(menu, &label, &action, &icon), &action);
            continue;
        }
        let (Some(action), Some(label), Some(icon)) =
            (attr("custom"), attr("label"), attr("symbolic-icon"))
        else {
            continue;
        };
        menu.add_css_class("snap-actions");
        let image = gtk::Image::from_icon_name(&icon);
        image.set_pixel_size(16);
        if action.ends_with(".delete") {
            image.add_css_class("error");
        }
        if action.ends_with(".restore-all") {
            image.add_css_class("warning");
        }
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        content.append(&image);
        content.append(&gtk::Label::new(Some(&label)));
        // Use the registered accelerator and the GTK menu style.
        let accelerator = gio::Application::default()
            .and_then(|app| app.downcast::<gtk::Application>().ok())
            .and_then(|app| app.accels_for_action(&action).into_iter().next())
            .and_then(|accel| gtk::accelerator_parse(&accel));
        if let Some((key, modifiers)) = accelerator {
            let shortcut = gtk::Label::builder()
                .css_name("accelerator")
                .label(gtk::accelerator_get_label(key, modifiers))
                .hexpand(true)
                .halign(gtk::Align::End)
                .build();
            content.append(&shortcut);
        }
        let button = gtk::Button::builder()
            .child(&content)
            .action_name(&action)
            .accessible_role(gtk::AccessibleRole::MenuItem)
            .css_classes(["flat", "menuitem"])
            .hexpand(true)
            .build();
        button.update_property(&[gtk::accessible::Property::Label(&label)]);
        button.connect_clicked(glib::clone!(
            #[weak]
            menu,
            move |_| menu.popdown()
        ));
        menu.add_child(&button, &action);
    }
}

/// Calls `f` for `widget` and every widget inside it.
pub fn walk(widget: &gtk::Widget, f: &mut dyn FnMut(&gtk::Widget)) {
    f(widget);
    let mut child = widget.first_child();
    while let Some(c) = child {
        walk(&c, f);
        child = c.next_sibling();
    }
}

/// Limits a submenu to `rows` visible items: they scroll below its title row,
/// which stays in place. Does nothing if the submenu is shorter.
pub fn limit_submenu(menu: &gtk::PopoverMenu, label: &str, rows: i32) {
    // The submenu's title row (with the back arrow) carries its label
    let mut title = None;
    walk(menu.upcast_ref(), &mut |w| {
        if title.is_none() && w.css_name() == "modelbutton" && w.has_css_class("title") {
            let mut matches = false;
            walk(w, &mut |l| {
                matches |= l.downcast_ref::<gtk::Label>().is_some_and(|l| l.label() == label);
            });
            if matches {
                title = Some(w.clone());
            }
        }
    });
    let Some(title) = title else { return };
    // The items are in a box right after the title, inside the submenu's page
    let Some(page) = title.parent().and_then(|p| p.downcast::<gtk::Box>().ok()) else { return };
    let Some(list) = title.next_sibling().and_then(|w| w.downcast::<gtk::Box>().ok()) else { return };
    let mut count = 0;
    let mut next = list.first_child();
    while let Some(w) = next {
        count += 1;
        next = w.next_sibling();
    }
    if count <= rows {
        return;
    }
    page.remove(&list);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .child(&list)
        .build();
    page.append(&scroller);
    // Row height is only known once styled: measure it when shown
    scroller.connect_map(move |s| {
        if let Some(row) = list.first_child() {
            let height = row.measure(gtk::Orientation::Vertical, -1).1;
            if height > 0 {
                s.set_max_content_height(height * rows);
            }
        }
    });
}
