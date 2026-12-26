//! Changelog of the already loaded comparison, without reading any files.
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::browser::Browser;
use crate::changes::{self, Class, Entry, When};
use crate::i18n::tr;
use crate::props::open_props;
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

fn date(when: When) -> String {
    let text = |t| {
        glib::DateTime::from_unix_local(t)
            .and_then(|d| d.format("%e %b %Y, %H:%M:%S"))
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    };
    match when {
        When::At(t) => text(t),
        When::NoLaterThan(t) => crate::trf!("No later than {date}", date = text(t)),
        When::Unknown => tr("Date unknown").to_string(),
    }
}

fn icon(class: Class) -> gtk::Image {
    let icon = gtk::Image::from_icon_name(match class {
        Class::Created => "list-add-symbolic",
        Class::Modified => "document-edit-symbolic",
        Class::Deleted => "list-remove-symbolic",
    });
    icon.add_css_class(class.css());
    icon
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

fn chronological_changelog(title: &str, rows: &[(Entry, When)]) -> String {
    use std::fmt::Write;
    let mut out = format!("{} · {}\n\n", tr("Changelog"), single_line(title));
    for (entry, when) in rows {
        let class = Class::of(entry.status.unwrap_or(0));
        let _ = writeln!(out, "- {} · {} · {}", date(*when), class.label(), single_line(&entry.path));
    }
    if rows.is_empty() {
        let _ = writeln!(out, "{}", tr("No changes"));
    }
    out
}

/// Totals side by side, each with the same width.
fn totals(groups: &[Vec<Entry>; 3], filter: Option<Class>) -> gtk::Box {
    let card = gtk::Box::builder().css_classes(["card"]).build();
    let widths = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
    for (class, rows) in ORDER.into_iter().zip(groups).filter(|(class, _)| filter.is_none_or(|f| f == *class)) {
        if card.first_child().is_some() {
            card.append(&gtk::Separator::builder().orientation(gtk::Orientation::Vertical).margin_top(9).margin_bottom(9).build());
        }
        let cell = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .hexpand(true)
            .margin_top(9)
            .margin_bottom(9)
            .margin_start(6)
            .margin_end(6)
            .build();
        cell.append(&gtk::Label::builder().label(rows.len().to_string()).css_classes(["title-3", class.css()]).build());
        cell.append(
            &gtk::Label::builder()
                .label(heading(class))
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["caption", "dim-label"])
                .build(),
        );
        widths.add_widget(&cell);
        card.append(&cell);
    }
    card
}

/// Adds `count` rows to `group`, a page at a time.
fn add_paged(group: &adw::PreferencesGroup, count: usize, make: impl Fn(usize) -> adw::ActionRow + 'static) {
    let more = adw::ActionRow::builder().activatable(true).build();
    more.add_prefix(&gtk::Image::from_icon_name("view-more-horizontal-symbolic"));
    let shown = Cell::new(0);
    let weak_group = group.downgrade();
    let append = move |more: &adw::ActionRow| {
        let Some(group) = weak_group.upgrade() else {
            return;
        };
        if more.parent().is_some() {
            group.remove(more);
        }
        let end = (shown.get() + PAGE).min(count);
        for i in shown.get()..end {
            group.add(&make(i));
        }
        shown.set(end);
        let left = count - end;
        if left > 0 {
            more.set_title(&crate::trf!("Show {arg0} more", arg0 = left.min(PAGE)));
            more.set_subtitle(&crate::trf!("{left} of {arg0} remaining", left = left, arg0 = count));
            group.add(more);
        }
    };
    append(&more);
    more.connect_activated(append);
}

pub(crate) fn push_history(ui: &Rc<Ui>, st: &Rc<RefCell<Browser>>, go_to_dir: Rc<dyn Fn(String)>) {
    let (tree, filter, cfg, a, b, generation, base, separate) = {
        let s = st.borrow();
        let Some(tree) = s.tree() else {
            return ui.toast(tr("Wait for the comparison to load"));
        };
        (tree, s.filter(), s.cfg.clone(), s.a, s.b, s.generation, s.base_new.clone(), s.separate)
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
        .icon_name("document-save-symbolic")
        .tooltip_text(tr("Save changelog"))
        .sensitive(false)
        .build();
    save.update_property(&[gtk::accessible::Property::Label(tr("Save changelog"))]);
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
        let empty = groups.iter().all(Vec::is_empty);
        if empty {
            summary.add(&adw::ActionRow::builder().title(tr("No changes")).build());
        }
        let counts = adw::PreferencesGroup::new();
        counts.add(&totals(&groups, filter));
        content.add(&counts);

        let make_row: Rc<dyn Fn(&Entry, Option<When>) -> adw::ActionRow> = {
            let (ui, st) = (ui.clone(), st.clone());
            Rc::new(move |e, when| {
                let row = adw::ActionRow::builder()
                    .title(single_line(&e.path))
                    .use_markup(false)
                    .activatable(true)
                    .build();
                if let Some(when) = when {
                    row.set_subtitle(&date(when));
                }
                row.add_prefix(&icon(Class::of(e.status.unwrap_or(0))));
                row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
                crate::browser::attach_entry_menu(&row, &ui, &st, e, generation, |menu| menu);
                let (ui, st, go_to_dir, e) = (ui.clone(), st.clone(), go_to_dir.clone(), e.clone());
                row.connect_activated(move |_| {
                    if e.is_dir {
                        ui.content_nav.pop();
                        go_to_dir(e.path.clone());
                    } else {
                        open_props(&ui, &st, &e.path, e.status, generation);
                    }
                });
                row
            })
        };

        // ── The two orders, as tabs ──
        let by_kind = gtk::ToggleButton::builder().active(true).build();
        let by_time = gtk::ToggleButton::builder().group(&by_kind).build();
        let tabs = gtk::Box::builder()
            .homogeneous(true)
            .halign(gtk::Align::Center)
            .css_classes(["linked"])
            .build();
        for (tab, label) in [(&by_kind, tr("Show by operation")), (&by_time, tr("Show in chronological order"))] {
            tab.set_child(Some(&gtk::Label::builder().label(label).ellipsize(gtk::pango::EllipsizeMode::End).build()));
            tab.set_tooltip_text(Some(label));
            tabs.append(tab);
        }
        let tabs_group = adw::PreferencesGroup::builder().visible(!empty).build();
        tabs_group.add(&tabs);
        content.add(&tabs_group);

        for (index, class) in ORDER.into_iter().enumerate() {
            let count = groups[index].len();
            if count == 0 {
                continue;
            }
            let group = adw::PreferencesGroup::builder()
                .title(format!("{} ({count})", heading(class)))
                .build();
            by_kind.bind_property("active", &group, "visible").sync_create().build();
            content.add(&group);
            let (groups, make_row) = (groups.clone(), make_row.clone());
            add_paged(&group, count, move |i| make_row(&groups[index][i], None));
        }

        let timeline = adw::PreferencesGroup::builder().visible(false).build();
        by_time.bind_property("active", &timeline, "visible").build();
        content.add(&timeline);
        // The dates are read from the disk, only when asked for
        let dated: Rc<RefCell<Option<Arc<Vec<(Entry, When)>>>>> = Rc::default();
        {
            let (ui, cfg, groups, dated, save) = (ui.clone(), cfg.clone(), groups.clone(), dated.clone(), save.clone());
            let started = Cell::new(false);
            by_time.connect_toggled(move |tab| {
                save.set_sensitive(!tab.is_active() || dated.borrow().is_some());
                if !tab.is_active() || started.replace(true) {
                    return;
                }
                let loading = info_row(tr("Changelog"), tr("Loading…"));
                timeline.add(&loading);
                let (ui, cfg, groups, dated, save) = (ui.clone(), cfg.clone(), groups.clone(), dated.clone(), save.clone());
                let (timeline, make_row, base) = (timeline.clone(), make_row.clone(), base.clone());
                glib::spawn_future_local(async move {
                    let read = move || {
                        let entries = groups.iter().flatten().cloned().collect();
                        changes::chronological(entries, base.as_deref())
                    };
                    let rows = match ui.proxy().filter(|_| separate && b != 0) {
                        // LVM: the snapshot is mounted only while it is read
                        Some(proxy) => crate::browser::with_snapshots(&proxy, &cfg, &[b], read).await.ok(),
                        None => gio::spawn_blocking(read).await.ok(),
                    };
                    timeline.remove(&loading);
                    let Some(rows) = rows else {
                        timeline.add(&info_row(tr("Changelog"), tr("Could not load changes")));
                        return;
                    };
                    let rows = Arc::new(rows);
                    dated.replace(Some(rows.clone()));
                    save.set_sensitive(true);
                    add_paged(&timeline, rows.len(), move |i| make_row(&rows[i].0, Some(rows[i].1)));
                });
            });
        }

        save.set_sensitive(true);
        save.connect_clicked(move |_| {
            let (ui, groups, title) = (ui.clone(), groups.clone(), title.clone());
            // In the order that is being shown
            let dated = dated.borrow().clone().filter(|_| by_time.is_active());
            let dialog = gtk::FileDialog::builder()
                .title(tr("Save changelog"))
                .initial_name(format!("changelog-{cfg}-{a}-{b}.txt"))
                .build();
            glib::spawn_future_local(async move {
                let Ok(dest) = dialog.save_future(Some(&ui.window)).await else {
                    return;
                };
                let Ok(text) = gio::spawn_blocking(move || match dated {
                    Some(rows) => chronological_changelog(&title, &rows),
                    None => changelog(&title, &groups),
                }).await else {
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
    fn chronological_export() {
        let mut tree = changes::Tree::new();
        assert!(chronological_changelog("home", &[]).contains("No changes"));
        tree.insert("/gone\nline", DELETED);
        let entry = changes::all_changes(&tree, None).remove(0);
        let text = chronological_changelog("home", &[(entry.clone(), When::Unknown), (entry, When::NoLaterThan(0))]);
        assert!(text.contains("\n- Date unknown · Deleted · /gone\\nline\n"));
        assert!(text.contains("\n- No later than "));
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
