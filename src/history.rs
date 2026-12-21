//! Changelog of the already loaded comparison, without reading any files.
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::browser::Browser;
use crate::changes::{self, Class, Entry};
use crate::i18n::tr;
use crate::props::push_props;
use crate::window::{info_row, Ui};

const PAGE: usize = 200;
const ORDER: [Class; 3] = [Class::Created, Class::Modified, Class::Deleted];

fn heading(class: Class) -> &'static str {
    match class {
        Class::Created => tr("Added items"),
        Class::Modified => tr("Modified items"),
        Class::Deleted => tr("Deleted items"),
    }
}

fn sections(tree: &changes::Tree, filter: Option<Class>) -> [Vec<Entry>; 3] {
    let mut groups = [Vec::new(), Vec::new(), Vec::new()];
    for entry in changes::all_changes(tree, filter) {
        let index = match Class::of(entry.status.unwrap_or(0)) {
            Class::Created => 0,
            Class::Modified => 1,
            Class::Deleted => 2,
        };
        groups[index].push(entry);
    }
    groups
}

// Keep one entry per line even for paths containing tabs or line breaks.
// Canonical paths already escape backslashes and non-UTF-8 bytes.
fn single_line(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

fn changelog(title: &str, groups: &[Vec<Entry>; 3]) -> String {
    use std::fmt::Write;
    let mut out = format!("{} · {}\n", tr("Changelog"), single_line(title));
    for (class, rows) in ORDER.into_iter().zip(groups) {
        if rows.is_empty() {
            continue;
        }
        let _ = writeln!(out, "\n{} ({})", heading(class), rows.len());
        for entry in rows {
            let _ = writeln!(out, "- {}", single_line(&entry.path));
        }
    }
    if groups.iter().all(Vec::is_empty) {
        let _ = writeln!(out, "\n{}", tr("No changes"));
    }
    out
}

pub(crate) fn push_history(ui: &Rc<Ui>, st: &Rc<RefCell<Browser>>, go_to_dir: Rc<dyn Fn(String)>) {
    let (tree, filter, cfg, a, b, generation) = {
        let s = st.borrow();
        let Some(tree) = s.tree() else {
            return ui.toast(tr("Wait for the comparison to load"));
        };
        (tree, s.filter(), s.cfg.clone(), s.a, s.b, s.generation)
    };
    let to = if b == 0 {
        tr("Current system").to_string()
    } else {
        format!("#{b}")
    };
    let mut title = format!("{cfg} · #{a} → {to}");
    if let Some(class) = filter {
        title.push_str(&format!(" · {} {}", tr("Filter"), heading(class)));
    }

    let content = adw::PreferencesPage::new();
    let summary = adw::PreferencesGroup::builder()
        .title(tr("Information"))
        .build();
    let loading = info_row(tr("Comparison"), tr("Loading…"));
    summary.add(&loading);
    content.add(&summary);

    let save = gtk::Button::builder()
        .child(
            &adw::ButtonContent::builder()
                .icon_name("document-save-symbolic")
                .label(tr("Save changelog"))
                .build(),
        )
        .sensitive(false)
        .build();
    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&adw::WindowTitle::new(tr("Changelog"), &title)));
    header.pack_end(&save);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&content));
    ui.content_nav
        .push(&adw::NavigationPage::new(&view, tr("Changelog")));

    let (ui, st) = (ui.clone(), st.clone());
    glib::spawn_future_local(async move {
        let result = gio::spawn_blocking(move || sections(&tree, filter)).await;
        summary.remove(&loading);
        let Ok(groups) = result else {
            summary.add(&info_row(tr("Changelog"), tr("Could not load changes")));
            return;
        };
        let groups = Arc::new(groups);
        summary.add(&info_row(tr("Comparison"), &title));
        if groups.iter().all(Vec::is_empty) {
            summary.add(&adw::ActionRow::builder().title(tr("No changes")).build());
        }
        for (index, class) in ORDER.into_iter().enumerate() {
            if filter.is_some_and(|f| f != class) {
                continue;
            }
            let count = groups[index].len();
            summary.add(&info_row(heading(class), &count.to_string()));
            if count == 0 {
                continue;
            }
            let group = adw::PreferencesGroup::builder()
                .title(format!("{} ({count})", heading(class)))
                .build();
            content.add(&group);
            let more = adw::ActionRow::builder().activatable(true).build();
            more.add_prefix(&gtk::Image::from_icon_name("view-more-horizontal-symbolic"));
            let shown = Cell::new(0);
            let (ui, st, go_to_dir, groups) =
                (ui.clone(), st.clone(), go_to_dir.clone(), groups.clone());
            let weak_group = group.downgrade();
            let append = move |more: &adw::ActionRow| {
                let Some(group) = weak_group.upgrade() else {
                    return;
                };
                if more.parent().is_some() {
                    group.remove(more);
                }
                let end = (shown.get() + PAGE).min(count);
                for e in &groups[index][shown.get()..end] {
                    let row = adw::ActionRow::builder()
                        .title(single_line(&e.path))
                        .use_markup(false)
                        .activatable(true)
                        .build();
                    let icon = gtk::Image::from_icon_name(match class {
                        Class::Created => "list-add-symbolic",
                        Class::Modified => "document-edit-symbolic",
                        Class::Deleted => "list-remove-symbolic",
                    });
                    icon.add_css_class(class.css());
                    row.add_prefix(&icon);
                    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
                    crate::browser::attach_entry_menu(&row, &ui, &st, e, generation);
                    let (ui, st, go_to_dir, e) =
                        (ui.clone(), st.clone(), go_to_dir.clone(), e.clone());
                    row.connect_activated(move |_| {
                        if e.is_dir {
                            ui.content_nav.pop();
                            go_to_dir(e.path.clone());
                        } else {
                            push_props(&ui, &st, &e.path, e.status, generation);
                        }
                    });
                    group.add(&row);
                }
                shown.set(end);
                let left = count - end;
                if left > 0 {
                    more.set_title(&crate::trf!("Show {arg0} more", arg0 = left.min(PAGE)));
                    more.set_subtitle(&crate::trf!(
                        "{left} of {arg0} remaining",
                        left = left,
                        arg0 = count
                    ));
                    group.add(more);
                }
            };
            append(&more);
            more.connect_activated(append);
        }

        save.set_sensitive(true);
        save.connect_clicked(move |_| {
            let (ui, groups, title) = (ui.clone(), groups.clone(), title.clone());
            let dialog = gtk::FileDialog::builder()
                .title(tr("Save changelog"))
                .initial_name(format!("changelog-{cfg}-{a}-{b}.txt"))
                .build();
            glib::spawn_future_local(async move {
                let Ok(dest) = dialog.save_future(Some(&ui.window)).await else {
                    return;
                };
                let Ok(text) = gio::spawn_blocking(move || changelog(&title, &groups)).await else {
                    return ui.toast(tr("Could not save"));
                };
                match dest
                    .replace_contents_future(
                        text.into_bytes(),
                        None,
                        false,
                        gio::FileCreateFlags::PRIVATE | gio::FileCreateFlags::REPLACE_DESTINATION,
                    )
                    .await
                {
                    Ok(_) => ui.toast(tr("Changelog saved")),
                    Err((_, e)) => ui.toast(&e.to_string()),
                }
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapper::{CREATED, DELETED};

    #[test]
    fn grouped_paths_and_filter() {
        let mut tree = changes::Tree::new();
        tree.insert("/etc/z", CREATED);
        tree.insert("/etc/a", CREATED);
        tree.insert("/gone", DELETED);
        tree.insert("/name\nline", 8);
        let text = changelog("home", &sections(&tree, None));
        assert_eq!(text, "Changelog · home\n\nAdded items (2)\n- /etc/a\n- /etc/z\n\nModified items (1)\n- /name\\nline\n\nDeleted items (1)\n- /gone\n");
        let text = changelog("home", &sections(&tree, Some(Class::Deleted)));
        assert_eq!(text, "Changelog · home\n\nDeleted items (1)\n- /gone\n");
    }

    #[test]
    fn export_includes_all_pages_and_handles_empty_list() {
        let mut tree = changes::Tree::new();
        assert!(changelog("home", &sections(&tree, None)).contains("No changes"));
        for i in 0..=PAGE {
            tree.insert(&format!("/item-{i}"), 8);
        }
        assert_eq!(
            changelog("home", &sections(&tree, None))
                .matches("\n- ")
                .count(),
            PAGE + 1
        );
    }
}
