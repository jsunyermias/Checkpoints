//! The changelog as text, and its parts.

use gtk::glib;

use crate::changes::{self, Class, Entry, When};
use crate::i18n::tr;

pub(crate) const ORDER: [Class; 3] = [Class::Created, Class::Modified, Class::Deleted];

pub(crate) fn heading(class: Class) -> &'static str {
    match class {
        Class::Created => tr("Added items"),
        Class::Modified => tr("Modified items"),
        Class::Deleted => tr("Deleted items"),
    }
}

pub(crate) fn sections(tree: &changes::Tree, filter: Option<Class>) -> [Vec<Entry>; 3] {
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

pub(crate) fn date(when: When) -> String {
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

pub(crate) fn changelog(title: &str, groups: &[Vec<Entry>; 3]) -> String {
    use std::fmt::Write;
    let mut out = format!("{} · {}\n", tr("Changelog"), changes::exact(title));
    for (class, rows) in ORDER.into_iter().zip(groups) {
        if rows.is_empty() {
            continue;
        }
        let _ = writeln!(out, "\n{} ({})", heading(class), rows.len());
        for entry in rows {
            let _ = writeln!(out, "- {}", changes::exact(&entry.path));
        }
    }
    if groups.iter().all(Vec::is_empty) {
        let _ = writeln!(out, "\n{}", tr("No changes"));
    }
    out
}

/// The changes of `paths`, or all of them, grouped as in the changelog.
pub(crate) fn changes_text(tree: &changes::Tree, paths: Option<&[String]>) -> String {
    let all;
    let paths = match paths {
        Some(paths) => paths,
        None => {
            all = tree.changed_under("/", None);
            &all
        }
    };
    let mut groups = [Vec::new(), Vec::new(), Vec::new()];
    for path in paths {
        let class = Class::of(tree.find(path).and_then(|i| tree.node(i).status).unwrap_or(0));
        if let Some(index) = ORDER.iter().position(|c| *c == class) {
            groups[index].push(changes::exact(path));
        }
    }
    ORDER.into_iter().zip(groups).filter(|(_, rows)| !rows.is_empty())
        .map(|(class, rows)| format!("{} ({})\n{}", heading(class), rows.len(), rows.join("\n")))
        .collect::<Vec<_>>().join("\n\n")
}

pub(crate) fn chronological_changelog(title: &str, rows: &[(Entry, When)]) -> String {
    use std::fmt::Write;
    let mut out = format!("{} · {}\n\n", tr("Changelog"), changes::exact(title));
    for (entry, when) in rows {
        let class = Class::of(entry.status.unwrap_or(0));
        let _ = writeln!(out, "- {} · {} · {}", date(*when), class.label(), changes::exact(&entry.path));
    }
    if rows.is_empty() {
        let _ = writeln!(out, "{}", tr("No changes"));
    }
    out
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
    fn restore_lists_only_what_it_changes() {
        let mut tree = changes::Tree::new();
        tree.insert("/etc/z", CREATED);
        tree.insert("/gone", DELETED);
        tree.insert("/name\nline", 8);
        assert_eq!(changes_text(&tree, None), "Added items (1)\n/etc/z\n\nModified items (1)\n/name\\nline\n\nDeleted items (1)\n/gone");
        assert_eq!(changes_text(&tree, Some(&["/gone".into()])), "Deleted items (1)\n/gone");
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
        for i in 0..=200 {
            tree.insert(&format!("/item-{i}"), 8);
        }
        assert_eq!(
            changelog("home", &sections(&tree, None))
                .matches("\n- ")
                .count(),
            201
        );
    }

    /// What is confirmed: two names that look alike are not shown as the same.
    #[test]
    fn names_in_a_confirmation_are_exact() {
        let mut tree = changes::Tree::new();
        let names: [&[u8]; 4] = [b"/n-\xfe", b"/n-\xff", b"/n\n", b"/n\\n"];
        let texts: std::collections::HashSet<String> = names.iter().map(|name| {
            let path = changes::escape(name);
            tree.insert(&path, crate::snapper::CREATED);
            changes_text(&tree, Some(&[path]))
        }).collect();
        assert_eq!(texts.len(), 4);
        assert!(texts.iter().all(|t| t.lines().count() == 2));
    }
}
