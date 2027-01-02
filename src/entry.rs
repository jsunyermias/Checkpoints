//! An item of the changes, in the lists of the page and of the changelog, and its menu.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::changes;
use crate::comparison::Browser;
use crate::props::open_props;
use crate::restore::confirm_restore;
use crate::snapper;
use crate::window::Ui;

/// Context menu of a file or folder (browser and changelog).
/// `generation`: the comparison `e` comes from (the list or the changelog).
/// `complete` gets the menu of the entry each time it opens, to add to it or replace it.
pub(crate) fn attach_entry_menu(
    widget: &impl IsA<gtk::Widget>, ui: &Rc<Ui>, st: &Rc<RefCell<Browser>>, e: &changes::Entry, generation: u64,
    complete: impl Fn(gio::Menu) -> gio::Menu + 'static,
) {
    let group = gio::SimpleActionGroup::new();
    let add = |name: &str, enabled: bool, f: Box<dyn Fn()>| {
        let a = gio::SimpleAction::new(name, None);
        a.set_enabled(enabled);
        a.connect_activate(move |_, _| f());
        group.add_action(&a);
    };
    let changed = e.changed();
    {
        let (ui, st, e) = (ui.clone(), st.clone(), e.clone());
        add("props", true, Box::new(move || open_props(&ui, &st, &e.path, e.status, generation)));
    }
    {
        let (ui, st, e) = (ui.clone(), st.clone(), e.clone());
        add(
            "restore",
            changed,
            Box::new(move || {
                let paths = if e.is_dir {
                    match st.borrow().tree.as_ref() {
                        Some(t) => t.changed_under(&e.path, None),
                        None => return ui.toast(crate::i18n::tr("Wait for the comparison to load")),
                    }
                } else {
                    vec![e.path.clone()]
                };
                let scope = if e.is_dir {
                    crate::trf!("in {arg0}", arg0 = changes::display_marked(&e.path))
                } else {
                    crate::trf!("from {arg0}", arg0 = changes::display_marked(&e.path))
                };
                confirm_restore(&ui, &st, generation, paths, scope);
            }),
        );
    }
    {
        let (ui, st, e) = (ui.clone(), st.clone(), e.clone());
        add(
            "open",
            true,
            Box::new(move || {
                let s = st.borrow();
                // The snapshot's version (the old one); if it did not exist there, the new one
                let in_old = if s.separate {
                    s.cache.as_ref().and_then(|c| c.get(&e.path)).is_none_or(|[_, old]| old.is_some())
                } else {
                    // One that cannot be read is there, and it is not the new one
                    use std::io::ErrorKind::{NotADirectory, NotFound};
                    s.base_old.as_ref().is_some_and(|b| std::fs::symlink_metadata(changes::join(b, &e.path))
                        .err().is_none_or(|e| !matches!(e.kind(), NotFound | NotADirectory)))
                };
                let number = if in_old { s.a } else { s.b };
                if number != 0 {
                    let (cfg, shown, how) = (s.cfg.clone(), s.shown.clone(), if e.is_dir { Launch::Open } else { Launch::Containing });
                    drop(s);
                    return crate::window::launch_in_snapshot(&ui, &cfg, &shown, number, &e.path, how);
                }
                let Some(base) = s.base_new.clone() else {
                    return ui.toast(crate::i18n::tr("Cannot access the snapshot"));
                };
                drop(s);
                let file = gio::File::for_path(changes::join(&base, &e.path));
                let (ui, is_dir) = (ui.clone(), e.is_dir);
                glib::spawn_future_local(async move {
                    let launcher = gtk::FileLauncher::new(Some(&file));
                    let res = if is_dir {
                        launcher.launch_future(Some(&ui.window)).await
                    } else {
                        launcher.open_containing_folder_future(Some(&ui.window)).await
                    };
                    if let Err(err) = res {
                        ui.toast(&err.to_string());
                    }
                });
            }),
        );
    }
    {
        let (ui, e) = (ui.clone(), e.clone());
        add(
            "copy",
            true,
            Box::new(move || {
                ui.window.clipboard().set_text(&changes::display(&e.path));
                ui.toast(crate::i18n::tr("Path copied"));
            }),
        );
    }
    widget.insert_action_group("entry", Some(&group));

    let is_dir = e.is_dir;
    crate::widgets::attach_context_menu(widget, move || complete(entry_menu(is_dir, changed)));
}

pub(crate) fn entry_menu(is_dir: bool, changed: bool) -> gio::Menu {
    use crate::i18n::tr;
    let menu = gio::Menu::new();
    let s1 = gio::Menu::new();
    crate::menu::append(&s1, tr("Properties"), "entry.props", "document-properties-symbolic");
    if changed {
        let label = if is_dir { tr("Restore everything inside…") } else { tr("Restore…") };
        crate::menu::append(&s1, label, "entry.restore", "edit-undo-symbolic");
    }
    menu.append_section(None, &s1);
    let s2 = gio::Menu::new();
    crate::menu::append(&s2, tr("Explore in Files"), "entry.open", "folder-symbolic");
    crate::menu::append(&s2, tr("Copy path"), "entry.copy", "edit-copy-symbolic");
    menu.append_section(None, &s2);
    menu
}

/// How to open a path of a snapshot (see window::launch_in_snapshot).
#[derive(Clone, Copy)]
pub(crate) enum Launch {
    /// The file with its application, or the folder in Files.
    Open,
    /// The folder that contains it.
    Containing,
}

pub(crate) fn entry_widget(e: &changes::Entry) -> gtk::Box {
    let row = gtk::Box::builder()
        .spacing(12)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(6)
        .margin_end(6)
        .build();

    let icon = gtk::Image::from_icon_name(if e.is_dir {
        "folder-symbolic"
    } else if e.is_link {
        "insert-link-symbolic"
    } else {
        "text-x-generic-symbolic"
    });
    row.append(&icon);

    let labels = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .valign(gtk::Align::Center)
        .hexpand(true)
        .build();
    let name = gtk::Label::builder()
        .label(changes::display_marked(&e.name))
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::Middle)
        .build();
    labels.append(&name);

    let mut sub = Vec::new();
    if e.show_parent {
        let parent = e.path.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
        sub.push(if parent.is_empty() { "/".to_string() } else { changes::display(parent) });
    }
    if let Some(s) = e.status {
        if changes::Class::of(s) == changes::Class::Modified {
            let what = snapper::status_details(s).replacen(crate::i18n::tr("Modified"), "", 1);
            let what = what.trim_start_matches(" · ");
            if !what.is_empty() {
                sub.push(what.to_string());
            }
        }
        if !e.is_dir {
            let size = |v: Option<u64>| v.map(|n| glib::format_size(n).to_string());
            match (size(e.size_old), size(e.size_new)) {
                (Some(x), Some(y)) if x != y => sub.push(format!("{x} → {y}")),
                (Some(x), _) | (None, Some(x)) => sub.push(x),
                _ => {}
            }
        }
    }
    if e.is_dir && e.counts.total() > 0 {
        sub.push(e.counts.summary());
    }
    if !sub.is_empty() {
        labels.append(
            &gtk::Label::builder()
                .label(sub.join(" — "))
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .css_classes(["caption", "dim-label"])
                .build(),
        );
    }
    row.append(&labels);

    match e.status {
        Some(s) => {
            let class = changes::Class::of(s);
            row.append(
                &gtk::Label::builder()
                    .label(class.label())
                    .valign(gtk::Align::Center)
                    .css_classes(["caption-heading", class.css()])
                    .build(),
            );
        }
        None if e.counts.total() == 0 => {
            name.add_css_class("dim-label");
            icon.add_css_class("dim-label");
        }
        None => {}
    }
    if e.is_dir {
        row.append(&gtk::Image::from_icon_name("go-next-symbolic"));
    }
    row
}
