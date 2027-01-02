//! Changelog of the already loaded comparison, without reading any files.
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::browser::Browser;
use crate::changes::{self, Class, Entry, When};
use crate::i18n::tr;
use crate::props::open_props;
use crate::snapper;
use crate::window::{info_row, Ui};

/// The row of an item, with its date in the chronological order
type MakeRow = Rc<dyn Fn(&Entry, Option<When>) -> adw::ActionRow>;
/// The items in chronological order, once their dates are read
type Dated = Rc<RefCell<Option<Arc<Vec<(Entry, When)>>>>>;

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

fn changelog(title: &str, groups: &[Vec<Entry>; 3]) -> String {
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
fn changes_text(tree: &changes::Tree, paths: Option<&[String]>) -> String {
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

/// Box with the changes that a restore will undo, for its confirmation.
pub(crate) async fn changes_box(tree: Arc<changes::Tree>, paths: Option<Vec<String>>) -> gtk::ScrolledWindow {
    let text = gio::spawn_blocking(move || changes_text(&tree, paths.as_deref())).await.unwrap_or_default();
    let view = gtk::TextView::builder()
        .editable(false)
        .cursor_visible(false)
        .accepts_tab(false)
        .justification(gtk::Justification::Left)
        .top_margin(9)
        .bottom_margin(9)
        .left_margin(12)
        .right_margin(12)
        .build();
    view.update_property(&[gtk::accessible::Property::Label(tr("Changelog"))]);
    view.buffer().set_text(&text);
    gtk::ScrolledWindow::builder()
        .child(&view)
        .min_content_height(72)
        .max_content_height(240)
        .propagate_natural_height(true)
        .css_classes(["card"])
        .overflow(gtk::Overflow::Hidden)
        .build()
}

fn chronological_changelog(title: &str, rows: &[(Entry, When)]) -> String {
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

/// What is searched for, and the match being visited: (list, position).
#[derive(Default)]
struct Target {
    query: RefCell<String>,
    current: Cell<Option<(usize, usize)>>,
}

/// A list that only has some consecutive rows, with others before and after to load.
struct Paged {
    id: usize,
    list: gtk::ListBox,
    before: adw::ActionRow,
    after: adw::ActionRow,
    /// Text of each row, in lowercase, also of those not loaded
    names: Vec<String>,
    range: Cell<(usize, usize)>,
    rows: RefCell<VecDeque<adw::ActionRow>>,
    make: Box<dyn Fn(usize) -> adw::ActionRow>,
    target: Rc<Target>,
}

impl Paged {
    fn add_to(
        group: &adw::PreferencesGroup, id: usize, names: Vec<String>, target: &Rc<Target>,
        make: impl Fn(usize) -> adw::ActionRow + 'static,
    ) -> Rc<Self> {
        let more = || {
            let row = adw::ActionRow::builder().activatable(true).build();
            row.add_prefix(&gtk::Image::from_icon_name("view-more-horizontal-symbolic"));
            row
        };
        let paged = Rc::new(Self {
            id,
            list: gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build(),
            before: more(),
            after: more(),
            names,
            range: Cell::default(),
            rows: RefCell::default(),
            make: Box::new(make),
            target: target.clone(),
        });
        let weak = Rc::downgrade(&paged);
        paged.before.connect_activated(move |_| if let Some(p) = weak.upgrade() { p.load_before() });
        let weak = Rc::downgrade(&paged);
        paged.after.connect_activated(move |_| if let Some(p) = weak.upgrade() { p.load_after() });
        group.add(&paged.list);
        paged.load_after();
        paged
    }

    fn row(&self, i: usize) -> adw::ActionRow {
        let row = (self.make)(i);
        self.paint(&row, i);
        row
    }

    fn load_after(&self) {
        let (start, end) = self.range.get();
        let new_end = (end + PAGE).min(self.names.len());
        self.hide_more();
        for i in end..new_end {
            let row = self.row(i);
            self.list.append(&row);
            self.rows.borrow_mut().push_back(row);
        }
        self.show_more(start, new_end);
    }

    fn load_before(&self) {
        let (start, end) = self.range.get();
        let new_start = start.saturating_sub(PAGE);
        self.hide_more();
        for i in (new_start..start).rev() {
            let row = self.row(i);
            self.list.prepend(&row);
            self.rows.borrow_mut().push_front(row);
        }
        self.show_more(new_start, end);
    }

    fn hide_more(&self) {
        for more in [&self.before, &self.after] {
            if more.parent().is_some() {
                self.list.remove(more);
            }
        }
    }

    fn show_more(&self, start: usize, end: usize) {
        self.range.set((start, end));
        let count = self.names.len();
        for (more, left) in [(&self.before, start), (&self.after, count - end)] {
            more.set_title(&crate::trf!("Show {arg0} more", arg0 = left.min(PAGE)));
            more.set_subtitle(&crate::trf!("{left} of {arg0} remaining", left = left, arg0 = count));
        }
        if start > 0 {
            self.list.prepend(&self.before);
        }
        if end < count {
            self.list.append(&self.after);
        }
    }

    /// Loads row `i` if needed. Far from what is loaded, only its page is left: there can
    /// be tens of thousands of rows.
    fn reveal(&self, i: usize) -> Option<adw::ActionRow> {
        let (start, end) = self.range.get();
        if (end..end + PAGE).contains(&i) {
            self.load_after();
        } else if (start.saturating_sub(PAGE)..start).contains(&i) {
            self.load_before();
        } else if !(start..end).contains(&i) {
            self.hide_more();
            for row in self.rows.take() {
                self.list.remove(&row);
            }
            let page = i / PAGE * PAGE;
            self.range.set((page, page));
            self.load_after();
        }
        self.rows.borrow().get(i - self.range.get().0).cloned()
    }

    fn matches(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.names.len()).filter(|i| self.is_match(*i))
    }

    fn is_match(&self, i: usize) -> bool {
        let query = self.target.query.borrow();
        !query.is_empty() && self.names[i].contains(query.as_str())
    }

    fn paint(&self, row: &adw::ActionRow, i: usize) {
        let current = self.target.current.get() == Some((self.id, i));
        for (class, on) in [("search-match", self.is_match(i)), ("search-current", current)] {
            if on {
                row.add_css_class(class);
            } else {
                row.remove_css_class(class);
            }
        }
    }

    fn repaint(&self) {
        for (i, row) in self.rows.borrow().iter().enumerate() {
            self.paint(row, self.range.get().0 + i);
        }
    }
}

fn names<'a>(entries: impl Iterator<Item = &'a Entry>) -> Vec<String> {
    entries.map(|e| changes::exact(&e.path).to_lowercase()).collect()
}

/// The position after moving through `count` matches, going round at both ends.
fn step(at: usize, forward: bool, count: usize) -> usize {
    if forward { (at + 1) % count } else { (at + count - 1) % count }
}

/// Search as in browsers: nothing is hidden, the matches are highlighted and visited.
struct Find {
    entry: gtk::SearchEntry,
    position: gtk::Label,
    previous: gtk::Button,
    next: gtk::Button,
    target: Rc<Target>,
    /// By operation, and then the chronological one (`TIMELINE`)
    lists: RefCell<Vec<Rc<Paged>>>,
    chronological: Cell<bool>,
    matches: RefCell<Vec<(usize, usize)>>,
    at: Cell<usize>,
}

const TIMELINE: usize = ORDER.len();

impl Find {
    fn new() -> (Rc<Self>, gtk::SearchBar) {
        let button = |icon: &str, label: &str| {
            let button = gtk::Button::builder().icon_name(icon).tooltip_text(label).sensitive(false).build();
            button.update_property(&[gtk::accessible::Property::Label(label)]);
            button
        };
        let find = Rc::new(Self {
            entry: gtk::SearchEntry::builder().placeholder_text(tr("Search changes")).hexpand(true).build(),
            position: gtk::Label::builder().css_classes(["dim-label", "numeric"]).build(),
            previous: button("go-up-symbolic", tr("Previous match")),
            next: button("go-down-symbolic", tr("Next match")),
            target: Rc::default(),
            lists: RefCell::default(),
            chronological: Cell::default(),
            matches: RefCell::default(),
            at: Cell::default(),
        });
        let arrows = gtk::Box::builder().css_classes(["linked"]).build();
        arrows.append(&find.previous);
        arrows.append(&find.next);
        let content = gtk::Box::builder().spacing(6).build();
        content.append(&find.entry);
        content.append(&find.position);
        content.append(&arrows);
        let bar = gtk::SearchBar::builder()
            .child(&adw::Clamp::builder().maximum_size(500).child(&content).build())
            .build();
        bar.connect_entry(&find.entry);

        let go = |forward| {
            let weak = Rc::downgrade(&find);
            move || if let Some(find) = weak.upgrade() { find.go(forward) }
        };
        let (previous, next) = (go(false), go(true));
        find.previous.connect_clicked({ let f = previous.clone(); move |_| f() });
        find.next.connect_clicked({ let f = next.clone(); move |_| f() });
        find.entry.connect_previous_match({ let f = previous.clone(); move |_| f() });
        find.entry.connect_next_match({ let f = next.clone(); move |_| f() });
        find.entry.connect_activate({ let f = next.clone(); move |_| f() });
        let weak = Rc::downgrade(&find);
        find.entry.connect_search_changed(move |_| if let Some(find) = weak.upgrade() { find.update() });
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, mods| {
            use gtk::gdk::Key;
            match key {
                Key::Up => previous(),
                Key::Down => next(),
                Key::Return | Key::KP_Enter if mods.contains(gtk::gdk::ModifierType::SHIFT_MASK) => previous(),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        find.entry.add_controller(keys);
        (find, bar)
    }

    fn query(&self) -> String {
        self.entry.text().trim().to_lowercase()
    }

    /// After changing the text or the list shown. Stays on the same match if it still is one.
    fn update(&self) {
        self.target.query.replace(self.query());
        let matches: Vec<(usize, usize)> = self.lists.borrow().iter()
            .filter(|l| (l.id == TIMELINE) == self.chronological.get())
            .flat_map(|l| l.matches().map(|i| (l.id, i)).collect::<Vec<_>>())
            .collect();
        let at = self.target.current.get().and_then(|c| matches.iter().position(|m| *m == c)).unwrap_or(0);
        self.matches.replace(matches);
        self.at.set(at);
        self.show();
    }

    fn go(&self, forward: bool) {
        // The entry waits a little before saying that the text changed
        if *self.target.query.borrow() != self.query() {
            return self.update();
        }
        let count = self.matches.borrow().len();
        if count > 0 {
            self.at.set(step(self.at.get(), forward, count));
            self.show();
        }
    }

    fn show(&self) {
        let current = self.matches.borrow().get(self.at.get()).copied();
        let count = self.matches.borrow().len();
        self.target.current.set(current);
        self.previous.set_sensitive(count > 0);
        self.next.set_sensitive(count > 0);
        self.position.set_label(&match current {
            Some(_) => format!("{}/{count}", self.at.get() + 1),
            None if self.target.query.borrow().is_empty() => String::new(),
            None => tr("No results").to_string(),
        });
        let lists = self.lists.borrow();
        let row = current.and_then(|(id, i)| lists.iter().find(|l| l.id == id)?.reveal(i));
        for list in lists.iter() {
            list.repaint();
        }
        if let Some(row) = row {
            scroll_to(&row, &self.target);
        }
    }

    /// Before closing the search: otherwise the focus goes to the first row and the list
    /// scrolls to the top.
    fn leave(&self, button: &gtk::ToggleButton) {
        let row = self.target.current.get()
            .and_then(|(id, i)| self.lists.borrow().iter().find(|l| l.id == id)?.reveal(i));
        if !row.is_some_and(|row| row.grab_focus()) {
            button.grab_focus();
        }
    }
}

/// Centres the row if it is not in view. A row just added has no place until the next
/// frame, so `Viewport::scroll_to` would not find it.
fn scroll_to(row: &adw::ActionRow, target: &Rc<Target>) {
    let Some(viewport) = row.ancestor(gtk::Viewport::static_type()).and_downcast::<gtk::Viewport>() else { return };
    let (row, target, wanted) = (row.downgrade(), target.clone(), target.current.get());
    let frames = Cell::new(0);
    viewport.add_tick_callback(move |viewport, _| {
        frames.set(frames.get() + 1);
        let Some(row) = row.upgrade().filter(|_| target.current.get() == wanted && frames.get() < 60) else {
            return glib::ControlFlow::Break;
        };
        if frames.get() < 2 || row.height() == 0 {
            return glib::ControlFlow::Continue;
        }
        if let (Some(at), Some(scroll)) = (row.compute_bounds(viewport), viewport.vadjustment()) {
            let (top, height, page) = (f64::from(at.y()), f64::from(at.height()), scroll.page_size());
            if top < 0.0 || top + height > page {
                scroll.set_value(scroll.value() + top - (page - height) / 2.0);
            }
        }
        glib::ControlFlow::Break
    });
}

/// What the changelog is about: a comparison, as it was when its page was opened.
struct Subject {
    cfg: String,
    shown: Rc<snapper::Shown>,
    a: u32,
    b: u32,
    filter: Option<Class>,
    generation: u64,
    base: Option<String>,
}

impl Subject {
    fn title(&self) -> String {
        let to = if self.b == 0 {
            tr("Current system").to_string()
        } else {
            format!("#{}", self.b)
        };
        let mut title = format!("{} · #{} → {to}", self.cfg, self.a);
        if let Some(class) = self.filter {
            title.push_str(&format!(" · {} {}", tr("Filter"), heading(class)));
        }
        title
    }
}

/// The page while it loads: its content is added later.
struct Page {
    page: adw::NavigationPage,
    content: adw::PreferencesPage,
    summary: adw::PreferencesGroup,
    loading: adw::ActionRow,
    save: gtk::Button,
    find: Rc<Find>,
    search_btn: gtk::ToggleButton,
}

fn build_page(title: &str) -> Page {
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
    header.set_title_widget(Some(&adw::WindowTitle::new(tr("Changelog"), title)));
    header.pack_start(&save);
    let (find, search_bar) = Find::new();
    let search_btn = gtk::ToggleButton::builder()
        .icon_name("system-search-symbolic")
        .tooltip_text(tr("Search (Ctrl+F)"))
        .sensitive(false)
        .build();
    search_btn.bind_property("active", &search_bar, "search-mode-enabled").bidirectional().build();
    header.pack_end(&search_btn);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.add_top_bar(&search_bar);
    view.set_content(Some(&content));
    let page = adw::NavigationPage::new(&view, tr("Changelog"));
    page.add_controller(search_keys(&search_btn, &find));
    Page { page, content, summary, loading, save, find, search_btn }
}

fn search_keys(search_btn: &gtk::ToggleButton, find: &Rc<Find>) -> gtk::EventControllerKey {
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let (button, find) = (search_btn.downgrade(), Rc::downgrade(find));
        keys.connect_key_pressed(move |_, key, _, mods| {
            use gtk::gdk::{Key, ModifierType};
            let (Some(button), Some(find)) = (button.upgrade(), find.upgrade()) else {
                return glib::Propagation::Proceed;
            };
            if matches!(key, Key::f | Key::F) && mods.contains(ModifierType::CONTROL_MASK) && button.is_sensitive() {
                button.set_active(true);
                find.entry.grab_focus();
                find.entry.select_region(0, -1);
                return glib::Propagation::Stop;
            }
            // Closes the search before leaving the page
            if key == Key::Escape && button.is_active() {
                find.leave(&button);
                button.set_active(false);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    keys
}

fn row_maker(ui: &Rc<Ui>, st: &Rc<RefCell<Browser>>, go_to_dir: Rc<dyn Fn(String)>, generation: u64) -> MakeRow {
    let (ui, st) = (ui.clone(), st.clone());
    Rc::new(move |e, when| {
        let row = adw::ActionRow::builder()
            .title(changes::exact(&e.path))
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
}

/// The two orders, as tabs: half of the width each.
fn order_tabs() -> (gtk::ToggleButton, gtk::ToggleButton, adw::PreferencesGroup) {
    let by_kind = gtk::ToggleButton::builder().active(true).build();
    let by_time = gtk::ToggleButton::builder().group(&by_kind).build();
    let tabs = gtk::Box::builder()
        .homogeneous(true)
        .css_classes(["linked"])
        .build();
    for (tab, label) in [(&by_kind, tr("Show by operation")), (&by_time, tr("Show in chronological order"))] {
        tab.set_child(Some(&gtk::Label::builder().label(label).ellipsize(gtk::pango::EllipsizeMode::End).build()));
        tab.set_tooltip_text(Some(label));
        tabs.append(tab);
    }
    let tabs_group = adw::PreferencesGroup::new();
    tabs_group.add(&tabs);
    (by_kind, by_time, tabs_group)
}

/// A list for each kind of change, which are seen with that tab.
fn add_kinds(p: &Page, groups: &Arc<[Vec<Entry>; 3]>, by_kind: &gtk::ToggleButton, make_row: &MakeRow) {
    for (index, class) in ORDER.into_iter().enumerate() {
        let count = groups[index].len();
        if count == 0 {
            continue;
        }
        let group = adw::PreferencesGroup::builder()
            .title(format!("{} ({count})", heading(class)))
            .build();
        by_kind.bind_property("active", &group, "visible").sync_create().build();
        p.content.add(&group);
        let (names, groups, make_row) = (names(groups[index].iter()), groups.clone(), make_row.clone());
        let list = Paged::add_to(&group, index, names, &p.find.target, move |i| make_row(&groups[index][i], None));
        p.find.lists.borrow_mut().push(list);
    }
}

/// All the changes by date, which are read from the disk only when asked for.
fn add_timeline(
    ui: &Rc<Ui>,
    subject: &Rc<Subject>,
    p: &Page,
    groups: &Arc<[Vec<Entry>; 3]>,
    by_time: &gtk::ToggleButton,
    make_row: &MakeRow,
) -> Dated {
    let timeline = adw::PreferencesGroup::builder().visible(false).build();
    by_time.bind_property("active", &timeline, "visible").build();
    p.content.add(&timeline);
    let dated: Dated = Rc::default();
    let (ui, subject, groups, make_row) = (ui.clone(), subject.clone(), groups.clone(), make_row.clone());
    let read_rows = dated.clone();
    // Weak: `save` keeps the search and this tab
    let (save, find, search_btn) = (p.save.downgrade(), Rc::downgrade(&p.find), p.search_btn.downgrade());
    let started = Cell::new(false);
    by_time.connect_toggled(move |tab| {
        let (Some(save), Some(find)) = (save.upgrade(), find.upgrade()) else { return };
        save.set_sensitive(!tab.is_active() || read_rows.borrow().is_some());
        // Each order has its own search: changing closes it and clears the text
        if let Some(button) = search_btn.upgrade() {
            button.set_active(false);
        }
        find.entry.set_text("");
        find.chronological.set(tab.is_active());
        find.update();
        if !tab.is_active() || started.replace(true) {
            return;
        }
        let loading = info_row(tr("Changelog"), tr("Loading…"));
        timeline.add(&loading);
        let (ui, subject, groups, dated) = (ui.clone(), subject.clone(), groups.clone(), read_rows.clone());
        let (timeline, make_row) = (timeline.clone(), make_row.clone());
        glib::spawn_future_local(async move {
            let base = subject.base.clone();
            let read = move || {
                let entries = groups.iter().flatten().cloned().collect();
                changes::chronological(entries, base.as_deref())
            };
            let rows = match ui.proxy().filter(|_| subject.b != 0) {
                // LVM: the snapshot is mounted only while it is read
                Some(proxy) => crate::browser::with_snapshots(&proxy, &subject.cfg, &subject.shown, &[subject.b], read).await.ok(),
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
            let names = names(rows.iter().map(|r| &r.0));
            let list = Paged::add_to(&timeline, TIMELINE, names, &find.target, move |i| make_row(&rows[i].0, Some(rows[i].1)));
            find.lists.borrow_mut().push(list);
            if find.chronological.get() {
                find.update();
            }
        });
    });
    dated
}

/// In the order that is being shown: with `dated`, the chronological one.
async fn save_changelog(ui: &Rc<Ui>, subject: &Subject, groups: Arc<[Vec<Entry>; 3]>, dated: Option<Arc<Vec<(Entry, When)>>>) {
    let title = subject.title();
    let dialog = gtk::FileDialog::builder()
        .title(tr("Save changelog"))
        .initial_name(format!("changelog-{}-{}-{}.txt", subject.cfg, subject.a, subject.b))
        .build();
    let Ok(dest) = dialog.save_future(Some(&ui.window)).await else {
        return;
    };
    let _working = crate::window::working(ui);
    let Ok(text) = gio::spawn_blocking(move || match dated {
        Some(rows) => chronological_changelog(&title, &rows),
        None => changelog(&title, &groups),
    }).await else {
        return ui.not_saved(tr("Could not save"));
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
        Err((_, e)) => ui.not_saved(&e.to_string()),
    }
}

pub(crate) fn push_history(ui: &Rc<Ui>, st: &Rc<RefCell<Browser>>, go_to_dir: Rc<dyn Fn(String)>) {
    let (tree, subject) = {
        let s = st.borrow();
        let Some(tree) = s.tree() else {
            return ui.toast(tr("Wait for the comparison to load"));
        };
        let subject = Subject {
            cfg: s.cfg.clone(),
            shown: s.shown.clone(),
            a: s.a,
            b: s.b,
            filter: s.filter(),
            generation: s.generation,
            base: s.base_new.clone(),
        };
        (tree, Rc::new(subject))
    };
    let filter = subject.filter;
    let title = subject.title();
    let p = build_page(&title);
    ui.content_nav.push(&p.page);

    let (ui, make_row) = (ui.clone(), row_maker(ui, st, go_to_dir, subject.generation));
    glib::spawn_future_local(async move {
        let result = gio::spawn_blocking(move || sections(&tree, filter)).await;
        p.summary.remove(&p.loading);
        let Ok(groups) = result else {
            p.summary.add(&info_row(tr("Changelog"), tr("Could not load changes")));
            return;
        };
        let groups = Arc::new(groups);
        p.summary.add(&info_row(tr("Comparison"), &title));
        let empty = groups.iter().all(Vec::is_empty);
        if empty {
            p.summary.add(&adw::ActionRow::builder().title(tr("No changes")).build());
        }
        let counts = adw::PreferencesGroup::new();
        counts.add(&totals(&groups, filter));
        p.content.add(&counts);

        let (by_kind, by_time, tabs) = order_tabs();
        tabs.set_visible(!empty);
        p.content.add(&tabs);
        add_kinds(&p, &groups, &by_kind, &make_row);
        let dated = add_timeline(&ui, &subject, &p, &groups, &by_time, &make_row);

        p.save.set_sensitive(true);
        p.search_btn.set_sensitive(!empty);
        let find = p.find;
        p.save.connect_clicked(move |_| {
            // The button keeps the search alive as long as the page
            let _ = &find;
            let dated = dated.borrow().clone().filter(|_| by_time.is_active());
            let (ui, subject, groups) = (ui.clone(), subject.clone(), groups.clone());
            glib::spawn_future_local(async move { save_changelog(&ui, &subject, groups, dated).await });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapper::{CREATED, DELETED};

    #[test]
    fn search_goes_round() {
        assert_eq!((step(0, true, 3), step(2, true, 3)), (1, 0));
        assert_eq!((step(0, false, 3), step(2, false, 3)), (2, 1));
        assert_eq!((step(0, true, 1), step(0, false, 1)), (0, 0));
    }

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
