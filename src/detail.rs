//! The changes view of a snapshot: built by `push_detail` from small parts
//! that share the browser state (`Browser`) and the widgets of the page (`View`).
use super::*;

/// The widgets the parts of the page share. GTK objects: cloning is cheap.
#[derive(Clone)]
struct View {
    model: gtk::StringList,
    list: gtk::ListView,
    stack: gtk::Stack,
    status: adw::StatusPage,
    stage: gtk::Label,
    up_btn: gtk::Button,
    crumbs: gtk::Box,
    crumbs_scroll: gtk::ScrolledWindow,
    address: gtk::Entry,
    edit: gtk::ToggleButton,
    menu: gtk::MenuButton,
    source: gtk::DropDown,
    compare: gtk::DropDown,
    /// Names of the two versions, on the button that opens the selectors
    versions: [gtk::Label; 2],
    search_entry: gtk::SearchEntry,
    search_bar: gtk::SearchBar,
    page: adw::NavigationPage,
}

/// The circles of the rows on screen, with the path of each
type Circles = Rc<RefCell<Vec<(glib::WeakRef<gtk::CheckButton>, String)>>>;

/// What is selected in the list, which may be in several folders.
struct Selection {
    /// Selects or deselects everything shown
    all: gtk::CheckButton,
    count: gtk::Label,
    rows: Circles,
    /// The circles are being set to what is selected, not the other way round
    updating: Rc<std::cell::Cell<bool>>,
    update: Rc<dyn Fn()>,
}

pub(crate) fn push_detail(ui: &Rc<Ui>, cfg: &str, pre: &Snapshot, post: &Option<Snapshot>) {
    push_detail_at(ui, cfg, pre, post, None);
}

pub(crate) enum ExplorerAction {
    Action(&'static str),
    /// With the filter in use, if only what it shows is restored
    Restore(Vec<String>, Option<changes::Class>),
}

/// Use the ordinary comparison, including its generation and restore checks.
pub(crate) fn push_detail_at(ui: &Rc<Ui>, cfg: &str, pre: &Snapshot, post: &Option<Snapshot>,
    initial: Option<(String, ExplorerAction)>) {
    let Some(proxy) = ui.proxy() else { return };
    let subvolume = ui
        .configs
        .borrow()
        .iter()
        .find(|c| c.name == cfg)
        .map(|c| c.subvolume.clone())
        .unwrap_or_else(|| "/".into());
    // LVM snapshots are separate filesystems that snapper mounts on request:
    // mounted only while they are read (see with_snapshots).
    let separate_mounts = crate::browser::is_separate(ui, cfg);
    let (a, b) = match post {
        Some(p) => (pre.number, p.number),
        None => (pre.number, 0),
    };
    let st = Rc::new(RefCell::new(Browser {
        cfg: cfg.to_string(),
        a,
        b,
        tree: None,
        base_new: None,
        base_old: None,
        separate: separate_mounts,
        cache: None,
        path: initial.as_ref().map(|(path, _)| path.clone()).unwrap_or_else(|| "/".into()),
        filter: None,
        show_unchanged: true,
        query: String::new(),
        entries: Vec::new(),
        generation: 0,
        list_generation: 0,
        shown_generation: 0,
        listed_for: 0,
        busy: false,
        loaded_once: initial.is_some(),
        selected: Default::default(),
        on_restored: None,
    }));

    let sel = selection(&st);
    let v = build_view(ui, &st, &sel, pre, post);
    let refresh = painter(ui, &st, &v, &sel.update);
    let recompare = comparer(&st, &proxy, &v, &refresh, &sel.update, subvolume, separate_mounts);
    st.borrow_mut().on_restored = Some(Rc::downgrade(&recompare));
    connect_selection(ui, &st, &sel, &v);
    connect_navigation(ui, &st, &v, &refresh);
    let mut snapshots = ui.listed_snapshots.borrow().as_ref()
        .filter(|(name, _)| name == cfg)
        .map(|(_, rows)| rows.clone()).unwrap_or_default();
    snapshots.extend(std::iter::once(pre).chain(post.iter()).cloned());
    snapshots.retain(|row| row.number != 0);
    snapshots.sort_by_key(|row| std::cmp::Reverse(row.number));
    snapshots.dedup_by_key(|row| row.number);
    let snapshots = Rc::new(snapshots);
    let actions = detail_actions(ui, &st, &proxy, &v, &refresh, cfg, &snapshots);
    v.page.insert_action_group("detail", Some(&actions));

    if let Some((folder, action)) = initial {
        let pending = RefCell::new(Some(action));
        let page = v.page.downgrade();
        let st = st.clone();
        let ui = ui.clone();
        v.stack.connect_visible_child_name_notify(move |stack| {
            if stack.visible_child_name().as_deref() == Some("loading") { return; }
            let Some(action) = pending.take() else { return };
            let Some(page) = page.upgrade() else { return };
            let s = st.borrow();
            if (stack.visible_child_name().as_deref() == Some("status") && s.entries.is_empty() && s.separate)
                || ui.content_nav.visible_page().as_ref() != Some(&page) || s.generation != 1
                || s.path != folder || s.b != b || s.can_restore(1).is_err() { return; }
            drop(s);
            match action {
                ExplorerAction::Action(id) => actions.activate_action(id, None),
                ExplorerAction::Restore(entries, filter) => {
                    let paths = {
                        let s = st.borrow();
                        let Some(tree) = &s.tree else { return };
                        entries.iter().flat_map(|item| tree.changed_under(item, filter)).collect()
                    };
                    let scope = crate::trf!("in {arg0}", arg0 = changes::display_marked(&folder));
                    confirm_restore(&ui, &st, 1, paths, scope);
                }
            }
        });
    }

    ui.open_detail(&v.page, pre.number);
    recompare();
    comparison_selectors(ui, &st, &v, &recompare, &snapshots);
}

/// The selection, created first because the list updates it.
fn selection(st: &Rc<RefCell<Browser>>) -> Selection {
    let all = crate::selection::circle(crate::i18n::tr("Select all"));
    let count = crate::selection::counter();
    let rows: Circles = Rc::default();
    let updating = Rc::new(std::cell::Cell::new(false));
    let update: Rc<dyn Fn()> = {
        let (st, all, count, rows, updating) = (st.clone(), all.clone(), count.clone(), rows.clone(), updating.clone());
        Rc::new(move || {
            let s = st.borrow();
            let selectable = s.entries.iter().filter(|e| e.changed()).count();
            let here = s.entries.iter().filter(|e| s.selected.contains(&e.path)).count();
            let n = s.selected.len();
            updating.set(true);
            crate::selection::show_all_state(&all, crate::selection::all_state(here, selectable, n));
            rows.borrow_mut().retain(|(check, path)| {
                let Some(check) = check.upgrade() else { return false };
                check.set_active(s.selected.contains(path));
                true
            });
            updating.set(false);
            count.set_visible(n > 0);
            if n > 0 {
                count.set_text(&crate::trnf!("{n} item selected", "{n} items selected", n, n = n));
            }
        })
    };
    Selection { all, count, rows, updating, update }
}

/// Menu for the selected items (in this folder or in others).
fn selection_menu(n: usize) -> gio::Menu {
    let menu = gio::Menu::new();
    let actions = gio::Menu::new();
    crate::menu::append(&actions, &crate::trnf!("Restore {n} item…", "Restore {n} items…", n, n = n), "sel.restore", "edit-undo-symbolic");
    crate::menu::append(&actions, if n == 1 { crate::i18n::tr("Copy path") } else { crate::i18n::tr("Copy paths") }, "sel.copy", "edit-copy-symbolic");
    menu.append_section(None, &actions);
    menu.append_section(None, &crate::window::select_items("sel", n));
    menu
}

/// The page: list, path bar, search, header and menu.
fn build_view(ui: &Rc<Ui>, st: &Rc<RefCell<Browser>>, sel: &Selection, pre: &Snapshot, post: &Option<Snapshot>) -> View {
    let update_sel = sel.update.clone();
    // ── List ──
    let model = gtk::StringList::new(&[]);
    let factory = gtk::SignalListItemFactory::new();
    {
        let (st, ui, update_sel) = (st.clone(), ui.clone(), update_sel.clone());
        let (rows, updating) = (sel.rows.clone(), sel.updating.clone());
        factory.connect_bind(move |_, obj| {
            let Some(item) = obj.downcast_ref::<gtk::ListItem>() else { return };
            let Some(idx) = item
                .item()
                .and_downcast::<gtk::StringObject>()
                .and_then(|s| s.string().parse::<usize>().ok())
            else {
                return;
            };
            let s = st.borrow();
            if let Some(e) = s.entries.get(idx) {
                let w = entry_widget(e);
                let generation = st.borrow().listed_for;
                {
                    let (weak, path) = (Rc::downgrade(&st), e.path.clone());
                    attach_entry_menu(&w, &ui, &st, e, generation, move |menu| {
                        let Some(st) = weak.upgrade() else { return menu };
                        let s = st.borrow();
                        // On one of several selected items, the menu is for all of them
                        if s.selected.len() > 1 && s.selected.contains(&path) {
                            return selection_menu(s.selected.len());
                        }
                        if !s.selected.is_empty() || s.entries.iter().any(changes::Entry::changed) {
                            menu.append_section(None, &crate::window::select_items("sel", s.selected.len()));
                        }
                        menu
                    });
                }
                // Selection circle for items with changes (their own or inside).
                // Unchanged items get a disabled one, so every row keeps the
                // same indentation and they still stand apart.
                let check = crate::selection::circle(&crate::trf!("Select {arg0}", arg0 = changes::display_marked(&e.path)));
                if e.changed() {
                    check.set_tooltip_text(Some(crate::i18n::tr("Select")));
                    check.set_active(s.selected.contains(&e.path));
                    rows.borrow_mut().push((check.downgrade(), e.path.clone()));
                    let (st, update_sel, path, updating) = (st.clone(), update_sel.clone(), e.path.clone(), updating.clone());
                    check.connect_toggled(move |c| {
                        if updating.get() {
                            return;
                        }
                        if c.is_active() {
                            st.borrow_mut().selected.insert(path.clone());
                        } else {
                            st.borrow_mut().selected.remove(&path);
                        }
                        update_sel();
                    });
                } else {
                    check.set_sensitive(false);
                }
                // The circle has its own margins
                w.set_margin_start(0);
                w.set_spacing(6);
                w.prepend(&check);
                item.set_child(Some(&w));
            }
        });
    }
    let list = gtk::ListView::builder()
        .model(&gtk::NoSelection::new(Some(model.clone())))
        .factory(&factory)
        .single_click_activate(true)
        .css_classes(["navigation-sidebar", "explorer-list"])
        .build();

    let spinner = gtk::Spinner::builder()
        .spinning(true)
        .width_request(32)
        .height_request(32)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .build();
    let status = adw::StatusPage::new();
    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .build();
    let loading = gtk::Box::new(gtk::Orientation::Vertical, 12);
    loading.set_valign(gtk::Align::Center);
    let stage = gtk::Label::builder().wrap(true).css_classes(["dim-label"]).build();
    loading.append(&spinner);
    loading.append(&stage);
    stack.add_named(&loading, Some("loading"));
    stack.add_named(&status, Some("status"));
    stack.add_named(
        &gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&list)
            .build(),
        Some("list"),
    );

    // ── Path bar + comparison ──
    let up_btn = gtk::Button::builder()
        .icon_name("go-up-symbolic")
        .tooltip_text(crate::i18n::tr("Parent folder (Alt+↑)"))
        .build();
    let crumbs = gtk::Box::builder().spacing(0).build();
    let crumbs_scroll = crate::breadcrumbs::scroller(&crumbs);
    let source = version_selector(crate::i18n::tr("Snapshot to display"));
    let compare = version_selector(crate::i18n::tr("Compare with"));
    let pathbar = gtk::Box::builder()
        .spacing(6)
        .margin_start(6)
        .margin_end(6)
        .margin_top(6)
        .margin_bottom(6)
        .build();
    pathbar.append(&sel.all);
    pathbar.append(&up_btn);
    pathbar.append(&crumbs_scroll);
    let (address, edit) = crate::breadcrumbs::editor();
    pathbar.append(&address);
    pathbar.append(&edit);

    let search_entry = gtk::SearchEntry::builder()
        .placeholder_text(crate::i18n::tr("Search changes"))
        .hexpand(true)
        .build();
    let search_bar = gtk::SearchBar::builder()
        .child(&adw::Clamp::builder().maximum_size(500).child(&search_entry).build())
        .build();
    search_bar.connect_entry(&search_entry);


    // ── Header ──
    let menu_btn = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .tooltip_text(crate::i18n::tr("More Options"))
        .build();
    {
        // Made each time it opens: some options are only for the root
        let weak = Rc::downgrade(st);
        menu_btn.set_create_popup_func(move |button| {
            let root = weak.upgrade().is_some_and(|st| st.borrow().path == "/" && st.borrow().query.is_empty());
            let current = weak.upgrade().is_some_and(|st| st.borrow().b == 0);
            button.set_popover(Some(&crate::menu::popover(&detail_menu(root, current))));
        });
    }
    let search_btn = gtk::ToggleButton::builder()
        .icon_name("system-search-symbolic")
        .tooltip_text(crate::i18n::tr("Search (Ctrl+F)"))
        .build();
    search_btn
        .bind_property("active", &search_bar, "search-mode-enabled")
        .bidirectional()
        .build();

    let header = adw::HeaderBar::new();
    // Both selectors are behind one button, which says what is being compared
    let name = || gtk::Label::builder().ellipsize(gtk::pango::EllipsizeMode::End).width_chars(4).max_width_chars(24).build();
    let names = [name(), name()];
    let pair = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    pair.set_direction(gtk::TextDirection::Ltr);
    pair.append(&names[0]);
    pair.append(&gtk::Image::from_icon_name("go-next-symbolic"));
    pair.append(&names[1]);
    let selectors = gtk::Box::builder()
        .homogeneous(true)
        .spacing(12)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(6)
        .margin_end(6)
        .build();
    // In the same order as in the button
    selectors.set_direction(gtk::TextDirection::Ltr);
    for (selector, label) in [(&source, crate::i18n::tr("Snapshot to display")), (&compare, crate::i18n::tr("Compare with"))] {
        let side = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).width_request(SELECTOR_WIDTH).build();
        side.append(&gtk::Label::builder().label(label).xalign(0.0).css_classes(["caption-heading", "dim-label"]).build());
        side.append(selector);
        selectors.append(&side);
    }
    let popover = gtk::Popover::builder().child(&selectors).build();
    close_on_outside_click(&popover);
    let versions = gtk::MenuButton::builder()
        .child(&pair)
        .always_show_arrow(true)
        .tooltip_text(crate::i18n::tr("Comparison"))
        .popover(&popover)
        .css_classes(["flat"])
        .build();
    // Side by side if they fit in this column
    let column = header.downgrade();
    versions.set_create_popup_func(move |_| {
        let fits = column.upgrade().is_some_and(|h| h.width() >= 2 * SELECTOR_WIDTH + 60);
        selectors.set_orientation(if fits { gtk::Orientation::Horizontal } else { gtk::Orientation::Vertical });
    });
    header.set_title_widget(Some(&versions));
    let weak = Rc::downgrade(ui);
    crate::window::back_button(&header, move || {
        if let Some(ui) = weak.upgrade() {
            ui.close_detail();
        }
    });
    let props_btn = gtk::Button::builder()
        .icon_name("document-properties-symbolic")
        .tooltip_text(crate::i18n::tr("Properties"))
        .action_name("detail.properties")
        .build();
    header.pack_start(&props_btn);
    header.pack_end(&menu_btn);
    header.pack_end(&search_btn);

    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.add_top_bar(&search_bar);
    view.add_top_bar(&pathbar);
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&stack));
    overlay.add_overlay(&sel.count);
    view.set_content(Some(&overlay));
    let page = adw::NavigationPage::new(&view, &numbers_label(pre, post));
    // Escape goes back to the list through its own column (see Ui::close_detail)
    page.set_can_pop(false);
    search_bar.set_key_capture_widget(Some(&page));
    View {
        model, list, stack, status, stage, up_btn, crumbs, crumbs_scroll, address, edit, menu: menu_btn, source, compare,
        versions: names, search_entry, search_bar, page,
    }
}

/// The ⋮ menu of the page. `root`: the folder shown is that of the snapshot.
/// `current`: compared with the current system, not with another snapshot.
fn detail_menu(root: bool, current: bool) -> gio::Menu {
    let menu = gio::Menu::new();
    let s1 = gio::Menu::new();
    let s0 = gio::Menu::new();
    crate::menu::append(&s0, crate::i18n::tr("Changelog"), "detail.history", "view-list-bullet-symbolic");
    menu.append_section(None, &s0);
    if root {
        crate::menu::append(&s1, crate::i18n::tr("Properties of this folder"), "detail.folder-props", "document-properties-symbolic");
        crate::menu::append(&s1, crate::i18n::tr("Explore in Files"), "detail.open", "folder-symbolic");
        menu.append_section(None, &s1);
    }
    let s2 = gio::Menu::new();
    crate::menu::append_filters(&s2, "detail.filter");
    s2.append(Some(crate::i18n::tr("Show unchanged files")), Some("detail.show-unchanged"));
    menu.append_section(Some(crate::i18n::tr("Show")), &s2);
    let s4 = gio::Menu::new();
    crate::menu::append(&s4, crate::i18n::tr("Restore items shown…"), "detail.restore", "edit-undo-symbolic");
    let all = if current {
        crate::window::rollback_label()
    } else {
        crate::i18n::tr("_Undo all changes").replace('_', "") + "…"
    };
    crate::menu::append(&s4, &all, "detail.restore-all", "edit-undo-symbolic");
    crate::menu::append(&s4, crate::i18n::tr("Delete snapshot…"), "detail.delete", "user-trash-symbolic");
    menu.append_section(None, &s4);
    menu
}

/// Paints the current folder (or the search results). The listing (disk
/// reads included) is computed on another thread; here the result is only
/// applied if it is still the latest request.
fn painter(ui: &Rc<Ui>, st: &Rc<RefCell<Browser>>, v: &View, update_sel: &Rc<dyn Fn()>) -> Rc<dyn Fn()> {
    let (model, stack, status, crumbs, crumbs_scroll, up_btn) =
        (&v.model, &v.stack, &v.status, &v.crumbs, &v.crumbs_scroll, &v.up_btn);
    {
        let (st, model, stack, status, crumbs, crumbs_scroll, up_btn, ui) = (
            st.clone(),
            model.clone(),
            stack.clone(),
            status.clone(),
            crumbs.clone(),
            crumbs_scroll.clone(),
            up_btn.clone(),
            ui.clone(),
        );
        let update_sel = update_sel.clone();
        let weak_refresh: WeakRefresh = Rc::default();
        let f: Rc<dyn Fn()> = {
            let weak_refresh = weak_refresh.clone();
            Rc::new(move || {
                let (tree, path, filter, show_unchanged, query, bases, generation, comparison, mounts) = {
                    let mut s = st.borrow_mut();
                    let Some(tree) = s.tree.clone() else { return };
                    s.list_generation += 1;
                    // LVM: unchanged files are read from the snapshots themselves
                    let mounts = (s.separate && s.show_unchanged && s.filter.is_none() && s.query.is_empty())
                        .then(|| (s.cfg.clone(), [s.a, s.b]));
                    (
                        tree,
                        s.path.clone(),
                        s.filter,
                        s.show_unchanged,
                        s.query.clone(),
                        s.bases(),
                        s.list_generation,
                        s.generation,
                        mounts,
                    )
                };
                let (st, model, stack, status, crumbs, crumbs_scroll, up_btn, ui, weak_refresh) = (
                    st.clone(),
                    model.clone(),
                    stack.clone(),
                    status.clone(),
                    crumbs.clone(),
                    crumbs_scroll.clone(),
                    up_btn.clone(),
                    ui.clone(),
                    weak_refresh.clone(),
                );
                let update_sel = update_sel.clone();
                glib::spawn_future_local(async move {
                    let started = std::time::Instant::now();
                    let searching = !query.is_empty();
                    let total = tree.total;
                    let p = path.clone();
                    let read = move || {
                        if searching {
                            let (found, total_found) = changes::search(&tree, &query, filter, &bases, MAX_RESULTS);
                            (found, None, Some(total_found))
                        } else {
                            let (list, warning) = changes::list_dir(&tree, &p, filter, show_unchanged, &bases);
                            (list, warning, None)
                        }
                    };
                    let res = match (mounts, ui.proxy()) {
                        (Some((cfg, numbers)), Some(proxy)) => match with_snapshots(&proxy, &cfg, &numbers, read).await {
                            Ok(res) => Some(res),
                            Err(e) => {
                                // Only for the folder still requested, in place of the list:
                                // what was shown belongs to another folder
                                let mut s = st.borrow_mut();
                                if s.list_generation == generation && s.generation == comparison {
                                    // Nothing listed: no items from the previous folder to restore
                                    s.entries.clear();
                                    s.shown_generation = generation;
                                    s.listed_for = comparison;
                                    drop(s);
                                    update_sel();
                                    model.splice(0, model.n_items(), &[] as &[&str]);
                                    status.set_icon_name(Some("dialog-error-symbolic"));
                                    status.set_title(crate::i18n::tr("Cannot read the snapshots.").trim_end_matches('.'));
                                    status.set_description(Some(&glib::markup_escape_text(&snapper::describe_error(&e))));
                                    stack.set_visible_child_name("status");
                                }
                                None
                            }
                        },
                        _ => gio::spawn_blocking(read).await.ok(),
                    };
                    let Some((entries, warning, total_found)) = res else { return };

                    let mut s = st.borrow_mut();
                    if s.list_generation != generation || s.generation != comparison {
                        return; // another listing was already requested, or it belongs to another comparison
                    }
                    if let Some(w) = warning {
                        ui.toast(&w);
                    }
                    s.entries = entries;
                    s.shown_generation = generation;
                    s.listed_for = comparison;
                    let n = s.entries.len();
                    drop(s);
                    update_sel();

                    let ids: Vec<String> = (0..n).map(|i| i.to_string()).collect();
                    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
                    model.splice(0, model.n_items(), &ids);
                    glib::g_debug!("snapper-gtk", "Folder listing ({n} items): {:?}", started.elapsed());

                    // Breadcrumbs
                    while let Some(c) = crumbs.first_child() {
                        crumbs.remove(&c);
                    }
                    up_btn.set_sensitive(!searching && path != "/");
                    crumbs.set_sensitive(!searching);
                    // While searching, the number of results is shown instead of the path
                    if let Some(found) = total_found {
                        let text = match found {
                            0 => crate::i18n::tr("No results").to_string(),
                            f if f > n => crate::trf!("Showing {n} of {f} results; refine the search", n = n, f = f),
                            f => crate::trnf!("{n} result", "{n} results", f, n = f),
                        };
                        crumbs.append(
                            &gtk::Label::builder()
                                .label(text)
                                .margin_start(6)
                                .ellipsize(gtk::pango::EllipsizeMode::End)
                                .css_classes(["dim-label"])
                                .build(),
                        );
                        crumbs.set_sensitive(true);
                    }
                    if total_found.is_none() {
                        let (st, weak_refresh) = (st.clone(), weak_refresh.clone());
                        crate::breadcrumbs::append(&crumbs, &path, move |target| {
                            st.borrow_mut().path = target.to_owned();
                            if let Some(r) = weak_refresh.borrow().as_ref().and_then(|w| w.upgrade()) {
                                r();
                            }
                        });
                    }
                    let adj = crumbs_scroll.hadjustment();
                    glib::idle_add_local_once(move || adj.set_value(adj.upper()));

                    if n > 0 {
                        stack.set_visible_child_name("list");
                    } else if total == 0 {
                        status.set_icon_name(Some("emblem-ok-symbolic"));
                        status.set_title(crate::i18n::tr("No changes"));
                        status.set_description(Some(crate::i18n::tr("Both versions are identical")));
                        stack.set_visible_child_name("status");
                    } else {
                        status.set_icon_name(Some("system-search-symbolic"));
                        status.set_title(if searching { crate::i18n::tr("No results") } else { crate::i18n::tr("Nothing to show") });
                        status.set_description(Some(if searching {
                            crate::i18n::tr("Try a different name or remove the filter")
                        } else {
                            crate::i18n::tr("No changes of this kind in this folder")
                        }));
                        stack.set_visible_child_name("status");
                    }
                });
            })
        };
        *weak_refresh.borrow_mut() = Some(Rc::downgrade(&f));
        f
    }
}

/// Compares (a, b) and rebuilds the tree.
fn comparer(
    st: &Rc<RefCell<Browser>>, proxy: &SnapperProxy<'static>, v: &View, refresh: &Rc<dyn Fn()>,
    update_sel: &Rc<dyn Fn()>, subvolume: String, separate_mounts: bool,
) -> Rc<dyn Fn()> {
    let (stack, status, stage, page) = (&v.stack, &v.status, v.stage.clone(), v.page.downgrade());
    {
        let (st, proxy, stack, status, refresh, subvolume) =
            (st.clone(), proxy.clone(), stack.clone(), status.clone(), refresh.clone(), subvolume.clone());
        let update_sel = update_sel.clone();
        Rc::new(move || {
            let (cfg, a, b, generation) = {
                let mut s = st.borrow_mut();
                s.generation += 1;
                // A pending listing from the previous comparison is no longer painted
                s.list_generation += 1;
                s.busy = true;
                // Nothing from the previous comparison can be used to restore anymore.
                s.selected.clear();
                s.tree = None;
                s.entries.clear();
                s.base_new = None;
                s.base_old = None;
                (s.cfg.clone(), s.a, s.b, s.generation)
            };
            update_sel();
            if let Some(page) = page.upgrade() {
                page.set_title(&if b == 0 { crate::trf!("#{a} → current", a = a) } else { format!("#{a} → #{b}") });
            }
            let stage = stage.clone();
            stage.set_label(crate::i18n::tr("Comparing snapshots…"));
            stack.set_visible_child_name("loading");
            let (st, proxy, status, stack, refresh, subvolume) =
                (st.clone(), proxy.clone(), status.clone(), stack.clone(), refresh.clone(), subvolume.clone());
            glib::spawn_future_local(async move {
                let started = std::time::Instant::now();
                // Where each version is (on LVM, where snapper mounts it)
                let mounts = async {
                    let mut bases = Vec::new();
                    for n in [b, a] {
                        bases.push(if n == 0 {
                            Some(subvolume.clone())
                        } else {
                            snapper::mount_point(&proxy, &cfg, n).await.ok()
                        });
                    }
                    bases
                };
                let (res, mut bases) = futures_util::future::join(
                    snapper::compare(&proxy, &cfg, a, b, |n| {
                        if st.borrow().generation == generation {
                            stage.set_label(&crate::trf!("Processing changes ({n})…", n = n));
                        }
                    }), mounts,
                ).await;
                glib::g_debug!("snapper-gtk", "Comparison and mounts: {:?}", started.elapsed());
                if st.borrow().generation != generation {
                    return;
                }
                let base_old = bases.pop().flatten();
                let base_new = bases.pop().flatten();
                // LVM: read what the list shows once, with the snapshots mounted only meanwhile
                let (res, cache) = match res {
                    Ok(tree) if separate_mounts => {
                        let tree = std::sync::Arc::new(tree);
                        let (t, read_from) = (tree.clone(), changes::Bases { new: base_new.clone(), old: base_old.clone(), cache: None });
                        let cache = with_snapshots(&proxy, &cfg, &[a, b], move || changes::read_cache(&t, &read_from)).await;
                        if st.borrow().generation != generation {
                            return;
                        }
                        match cache {
                            Ok(cache) => (Ok(tree), Some(std::sync::Arc::new(cache))),
                            Err(e) => (Err(e), None),
                        }
                    }
                    other => (other.map(std::sync::Arc::new), None),
                };
                // No borrow is held across the awaits above
                let mut s = st.borrow_mut();
                s.busy = false;
                match res {
                    Ok(tree) => {
                        let keep = s.loaded_once && (s.show_unchanged || tree.find(&s.path).is_some());
                        s.loaded_once = true;
                        if !keep {
                            s.path = tree.start_path();
                        }
                        stage.set_label(crate::i18n::tr("Loading folder…"));
                        s.tree = Some(tree);
                        s.base_old = base_old;
                        s.base_new = base_new;
                        s.cache = cache;
                        drop(s);
                        refresh();
                    }
                    Err(e) => {
                        status.set_icon_name(Some("dialog-error-symbolic"));
                        status.set_title(crate::i18n::tr("Could not compare"));
                        status.set_description(Some(&glib::markup_escape_text(&snapper::describe_error(&e))));
                        stack.set_visible_child_name("status");
                    }
                }
            });
        })
    }
}

/// The circle that selects everything and the `sel` actions of the menus.
fn connect_selection(ui: &Rc<Ui>, st: &Rc<RefCell<Browser>>, sel: &Selection, v: &View) {
    let select_all = {
        // Everything visible now (the current folder or the results) that has changes
        let (st, update) = (st.clone(), sel.update.clone());
        move || {
            {
                let mut s = st.borrow_mut();
                let paths: Vec<String> = s.entries.iter().filter(|e| e.changed()).map(|e| e.path.clone()).collect();
                s.selected.extend(paths);
            }
            update();
        }
    };
    let clear = {
        let (st, update) = (st.clone(), sel.update.clone());
        move || {
            st.borrow_mut().selected.clear();
            update();
        }
    };
    {
        let (st, updating, select_all, clear) = (st.clone(), sel.updating.clone(), select_all.clone(), clear.clone());
        sel.all.connect_toggled(move |_| {
            if updating.get() {
                return;
            }
            let pending = {
                let s = st.borrow();
                s.entries.iter().any(|e| e.changed() && !s.selected.contains(&e.path))
            };
            if pending { select_all() } else { clear() }
        });
    }

    let group = gio::SimpleActionGroup::new();
    let add = |name: &str, f: Box<dyn Fn()>| {
        let a = gio::SimpleAction::new(name, None);
        a.connect_activate(move |_, _| f());
        group.add_action(&a);
    };
    add("all", Box::new(select_all));
    add("none", Box::new(clear.clone()));
    {
        let (ui, st) = (ui.clone(), st.clone());
        add("copy", Box::new(move || {
            let paths: Vec<String> = st.borrow().selected.iter().map(|p| changes::display(p)).collect();
            ui.window.clipboard().set_text(&paths.join("\n"));
        }));
    }
    {
        let (ui, st) = (ui.clone(), st.clone());
        let clear: Rc<dyn Fn()> = Rc::new(clear);
        add("restore", Box::new(move || {
            let paths = {
                let s = st.borrow();
                let Some(tree) = s.tree.as_ref() else {
                    return ui.toast(crate::i18n::tr("Wait for the comparison to load"));
                };
                // A selected folder contributes everything that changed inside it
                let mut all = std::collections::BTreeSet::new();
                for p in &s.selected {
                    match tree.find(p) {
                        Some(i) if !tree.node(i).children.is_empty() => all.extend(tree.changed_under(p, None)),
                        _ => {
                            all.insert(p.clone());
                        }
                    }
                }
                all.into_iter().collect::<Vec<_>>()
            };
            let scope = crate::i18n::tr("selected").to_string();
            let generation = st.borrow().listed_for;
            confirm_restore_then(&ui, &st, generation, paths, scope, Some(clear.clone()));
        }));
    }
    v.page.insert_action_group("sel", Some(&group));

    // The empty space of the list, and an empty folder
    let weak = Rc::downgrade(st);
    crate::window::attach_context_menu(&v.stack, move || {
        let Some(st) = weak.upgrade() else { return gio::Menu::new() };
        let s = st.borrow();
        if !s.selected.is_empty() {
            selection_menu(s.selected.len())
        } else if s.entries.iter().any(changes::Entry::changed) {
            crate::window::select_items("sel", 0)
        } else {
            gio::Menu::new()
        }
    });

    let (page, window) = (v.page.downgrade(), ui.window.downgrade());
    let keys = crate::window::page_keys(move |key, mods| {
        use gtk::gdk::{Key, ModifierType};
        let (Some(page), Some(window)) = (page.upgrade(), window.upgrade()) else { return false };
        let (ctrl, shift) = (mods.contains(ModifierType::CONTROL_MASK), mods.contains(ModifierType::SHIFT_MASK));
        match key {
            Key::a | Key::A if ctrl && shift => page.activate_action("sel.none", None).is_ok(),
            Key::a if ctrl => page.activate_action("sel.all", None).is_ok(),
            Key::c if ctrl => crate::window::activate_on_focus(&window, "entry.copy"),
            Key::Return if mods.contains(ModifierType::ALT_MASK) => crate::window::activate_on_focus(&window, "entry.props"),
            _ => false,
        }
    });
    v.page.add_controller(keys);
}

/// Opening entries, going up, the keyboard shortcuts and the search.
fn connect_navigation(ui: &Rc<Ui>, st: &Rc<RefCell<Browser>>, v: &View, refresh: &Rc<dyn Fn()>) {
    let (list, up_btn, search_entry, search_bar, page) = (&v.list, &v.up_btn, &v.search_entry, &v.search_bar, &v.page);
    {
        let (st, address, scroll) = (st.clone(), v.address.clone(), v.crumbs_scroll.clone());
        let (search, page) = (search_bar.clone(), page.downgrade());
        v.edit.connect_toggled(move |button| {
            let editing = button.is_active();
            scroll.set_visible(!editing);
            address.set_visible(editing);
            if editing {
                search.set_key_capture_widget(gtk::Widget::NONE);
                address.set_text(&st.borrow().path);
                address.grab_focus();
                address.select_region(0, -1);
            } else {
                search.set_key_capture_widget(page.upgrade().as_ref());
            }
        });
    }
    {
        let (st, refresh, edit) = (st.clone(), refresh.clone(), v.edit.downgrade());
        let (search, query) = (search_bar.clone(), search_entry.clone());
        v.address.connect_activate(move |entry| {
            let Some(edit) = edit.upgrade() else { return };
            let current = changes::join("", &st.borrow().path);
            let base = current.strip_prefix("/").unwrap_or(&current);
            let Some(path) = crate::breadcrumbs::edited_path(base, &entry.text()) else {
                entry.add_css_class("error");
                return;
            };
            edit.set_active(false);
            query.set_text("");
            search.set_search_mode(false);
            {
                let mut s = st.borrow_mut();
                // Keep explicit navigation even if the first comparison is still loading.
                s.loaded_once = true;
                s.path = crate::breadcrumbs::canonical(&path);
                s.query.clear();
            }
            refresh();
            edit.grab_focus();
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let edit = v.edit.clone();
        let address = v.address.clone();
        keys.connect_key_pressed(move |_, key, _, mods| {
            if key == gtk::gdk::Key::l && mods.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
                edit.set_active(true);
                address.grab_focus();
                address.select_region(0, -1);
                return glib::Propagation::Stop;
            }
            if key == gtk::gdk::Key::Escape && edit.is_active() {
                edit.set_active(false);
                edit.grab_focus();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        page.add_controller(keys);
    }
    {
        let (st, refresh, ui, search_entry) = (st.clone(), refresh.clone(), ui.clone(), search_entry.clone());
        list.connect_activate(move |_, pos| {
            let Some(e) = st.borrow().entries.get(pos as usize).cloned() else { return };
            if e.is_dir {
                st.borrow_mut().path = e.path.clone();
                if !search_entry.text().is_empty() {
                    search_entry.set_text(""); // back to the folder view
                }
                refresh();
            } else if e.status.is_some() {
                if st.borrow().tree.is_none() {
                    return;
                }
                let generation = st.borrow().listed_for;
                open_props(&ui, &st, &e.path, e.status, generation);
            } else if let Some((cfg, b)) = st.borrow().separate.then(|| (st.borrow().cfg.clone(), st.borrow().b)).filter(|(_, b)| *b != 0) {
                // LVM: snapper's user mount, like Explore in Files
                crate::window::launch_in_snapshot(&ui, &cfg, b, &e.path, Launch::Open);
            } else if let Some(base) = st.borrow().base_new.clone() {
                let file = gio::File::for_path(changes::join(&base, &e.path));
                let ui = ui.clone();
                glib::spawn_future_local(async move {
                    if let Err(err) = gtk::FileLauncher::new(Some(&file)).launch_future(Some(&ui.window)).await {
                        ui.toast(&err.to_string());
                    }
                });
            }
        });
    }

    let go_up = {
        let edit = v.edit.clone();
        let (st, refresh) = (st.clone(), refresh.clone());
        move || {
            edit.set_active(false);
            let mut s = st.borrow_mut();
            if s.path == "/" || !s.query.is_empty() {
                return;
            }
            s.path = match s.path.rsplit_once('/') {
                Some(("", _)) | None => "/".into(),
                Some((p, _)) => p.to_string(),
            };
            drop(s);
            refresh();
        }
    };
    {
        let go_up = go_up.clone();
        up_btn.connect_clicked(move |_| go_up());
    }
    {
        let go_up = go_up.clone();
        let shortcuts = gtk::ShortcutController::new();
        shortcuts.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("<Alt>Up"),
            Some(gtk::CallbackAction::new(move |_, _| {
                go_up();
                glib::Propagation::Stop
            })),
        ));
        let menu = v.menu.clone();
        shortcuts.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("<Alt>m"),
            Some(gtk::CallbackAction::new(move |_, _| {
                menu.popup();
                glib::Propagation::Stop
            })),
        ));
        let sb = search_bar.clone();
        shortcuts.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("<Control>f"),
            Some(gtk::CallbackAction::new(move |_, _| {
                sb.set_search_mode(true);
                glib::Propagation::Stop
            })),
        ));
        shortcuts.set_scope(gtk::ShortcutScope::Managed);
        page.add_controller(shortcuts);
    }
    {
        let (st, refresh) = (st.clone(), refresh.clone());
        search_entry.connect_search_changed(move |e| {
            st.borrow_mut().query = e.text().trim().to_string();
            refresh();
        });
    }
}

/// The actions of the ⋮ menu and of the properties button.
#[allow(clippy::too_many_arguments)]
fn detail_actions(
    ui: &Rc<Ui>, st: &Rc<RefCell<Browser>>, proxy: &SnapperProxy<'static>, v: &View,
    refresh: &Rc<dyn Fn()>, cfg: &str, snapshots: &Rc<Vec<Snapshot>>,
) -> gio::SimpleActionGroup {
    let subject = {
        let (st, snapshots) = (st.clone(), snapshots.clone());
        move || {
            let s = st.borrow();
            let pre = snapshots.iter().find(|row| row.number == s.a)?.clone();
            let post = snapshots.iter().find(|row| row.number == s.b && row.kind == 2 && row.pre_number == s.a).cloned();
            Some((pre, post))
        }
    };
    let search_entry = &v.search_entry;
    let actions = gio::SimpleActionGroup::new();
    let add = |name: &str, f: Box<dyn Fn()>| {
        let a = gio::SimpleAction::new(name, None);
        a.connect_activate(move |_, _| f());
        actions.add_action(&a);
    };
    {
        let (ui, st) = (ui.clone(), st.clone());
        add(
            "folder-props",
            Box::new(move || {
                if st.borrow().tree.is_none() {
                    return ui.toast(crate::i18n::tr("Wait for the comparison to load"));
                }
                let path = st.borrow().path.clone();
                let status = st
                    .borrow()
                    .tree
                    .as_ref()
                    .and_then(|t| t.find(&path).and_then(|i| t.node(i).status));
                let generation = st.borrow().listed_for;
                open_props(&ui, &st, &path, status, generation);
            }),
        );
    }
    {
        let (ui, cfg, subject) = (ui.clone(), cfg.to_string(), subject.clone());
        add("properties", Box::new(move || {
            if let Some((pre, post)) = subject() {
                settings::snapshot_properties_dialog(&ui, &cfg, &pre, &post);
            }
        }));
    }
    {
        let (ui, cfg, st) = (ui.clone(), cfg.to_string(), st.clone());
        add("delete", Box::new(move || {
            // snapperd is still reading the snapshot for this comparison, or
            // (LVM) the app has it mounted to list a folder
            if st.borrow().busy || st.borrow().shown_generation != st.borrow().list_generation {
                return ui.toast(crate::i18n::tr("Wait for the comparison to load"));
            }
            if let Some((pre, post)) = subject() { confirm_delete(&ui, &cfg, &pre, &post); }
        }));
    }
    {
        let (ui, cfg, proxy, st) = (ui.clone(), cfg.to_string(), proxy.clone(), st.clone());
        add(
            "open",
            Box::new(move || {
                let (ui, cfg, proxy) = (ui.clone(), cfg.clone(), proxy.clone());
                let path = st.borrow().path.clone();
                let target = st.borrow().a;
                glib::spawn_future_local(async move {
                    match snapper::mount(&proxy, &cfg, target, true, crate::browser::is_separate(&ui, &cfg)).await {
                        Ok(base) => {
                            let file = gio::File::for_path(changes::join(&base, &path));
                            let launcher = gtk::FileLauncher::new(Some(&file));
                            if let Err(e) = launcher.launch_future(Some(&ui.window)).await {
                                ui.toast(&e.to_string());
                            }
                        }
                        Err(e) => ui.toast(&snapper::describe_error(&e)),
                    }
                });
            }),
        );
    }
    {
        let (ui, st) = (ui.clone(), st.clone());
        add(
            "restore",
            Box::new(move || {
                let s = st.borrow();
                let generation = s.listed_for;
                if let Err(msg) = s.can_restore(generation) {
                    return ui.toast(msg);
                }
                let Some(tree) = s.tree.as_ref() else { return };
                let paths: Vec<String> = if s.query.is_empty() {
                    tree.changed_under(&s.path, s.filter)
                } else {
                    s.entries.iter().filter(|e| e.status.is_some()).map(|e| e.path.clone()).collect()
                };
                if paths.is_empty() {
                    return ui.toast(crate::i18n::tr("There are no changes to restore here"));
                }
                let scope = if s.query.is_empty() {
                    crate::trf!("in {arg0}", arg0 = changes::display(&s.path))
                } else {
                    crate::trf!("matching “{arg0}”", arg0 = s.query)
                };
                drop(s);
                confirm_restore(&ui, &st, generation, paths, scope);
            }),
        );
    }
    {
        let undo: Rc<dyn Fn()> = {
            let (ui, st) = (ui.clone(), st.clone());
            Rc::new(move || undo_all_dialog(&ui, &st))
        };
        add("undo-all", Box::new({
            let undo = undo.clone();
            move || undo()
        }));
        let (ui, st) = (ui.clone(), st.clone());
        add("restore-all", Box::new(move || {
            let (cfg, a, b, on_restored) = {
                let s = st.borrow();
                (s.cfg.clone(), s.a, s.b, s.on_restored.clone())
            };
            // Between two snapshots, only what changed from one to the other is undone
            if b != 0 {
                return undo();
            }
            let Some(date) = st.borrow().tree().map(|tree| tree.dates[0]) else {
                return ui.toast(crate::i18n::tr("Wait for the comparison to load"));
            };
            go_back(&ui, &cfg, (a, date), on_restored.and_then(|w| w.upgrade()), undo.clone());
        }));
    }
    {
        let filter = gio::SimpleAction::new_stateful("filter", Some(glib::VariantTy::STRING), &"all".to_variant());
        let (st2, refresh2) = (st.clone(), refresh.clone());
        let (st, refresh) = (st.clone(), refresh.clone());
        filter.connect_activate(move |a, p| {
            let Some(p) = p else { return };
            a.set_state(p);
            st.borrow_mut().filter = p.str().and_then(changes::Class::from_id);
            refresh();
        });
        actions.add_action(&filter);

        let unchanged = gio::SimpleAction::new_stateful("show-unchanged", None, &st2.borrow().show_unchanged.to_variant());
        let (st, refresh) = (st2.clone(), refresh2.clone());
        unchanged.connect_activate(move |a, _| {
            let on = !a.state().and_then(|v| v.get::<bool>()).unwrap_or(false);
            a.set_state(&on.to_variant());
            st.borrow_mut().show_unchanged = on;
            refresh();
        });
        actions.add_action(&unchanged);
    }
    {
        let (ui, st, refresh, search_entry) = (ui.clone(), st.clone(), refresh.clone(), search_entry.clone());
        let history = gio::SimpleAction::new("history", None);
        history.connect_activate(move |_, _| {
            let go_to_dir: Rc<dyn Fn(String)> = {
                let (st, refresh, search_entry) = (st.clone(), refresh.clone(), search_entry.clone());
                Rc::new(move |path| {
                    st.borrow_mut().path = path;
                    search_entry.set_text("");
                    refresh();
                })
            };
            crate::history::push_history(&ui, &st, go_to_dir);
        });
        actions.add_action(&history);
    }
    actions
}

const SELECTOR_WIDTH: i32 = 280;

/// Once the list of a dropdown inside `popover` closes, GTK no longer closes the
/// popover with a click outside, but still keeps the clicks from the window.
/// They reach the popover, as it holds the input.
fn close_on_outside_click(popover: &gtk::Popover) {
    let clicks = gtk::EventControllerLegacy::new();
    clicks.set_propagation_phase(gtk::PropagationPhase::Capture);
    clicks.connect_event(|controller, event| {
        let pressed = matches!(event.event_type(), gtk::gdk::EventType::ButtonPress | gtk::gdk::EventType::TouchBegin);
        let popover = controller.widget().and_downcast::<gtk::Popover>();
        let window = popover.as_ref().and_then(|p| p.root()).and_then(|r| r.surface());
        if let Some(popover) = popover.filter(|_| pressed && window.is_some() && event.surface() == window) {
            popover.popdown();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    popover.add_controller(clicks);
}

fn version_selector(label: &str) -> gtk::DropDown {
    let compare = gtk::DropDown::builder()
        .factory(&comparison_factory(false))
        .list_factory(&comparison_factory(true))
        .tooltip_text(label)
        .hexpand(true)
        .build();
    // Take the real size when opening, also after resizing the window.
    let mut child = compare.first_child();
    while let Some(widget) = child {
        // Adwaita draws the dropdown background on its toggle button.
        if widget.is::<gtk::ToggleButton>() {
            widget.add_css_class("flat");
        }
        if let Some(popup) = widget.downcast_ref::<gtk::Popover>() {
            let selector = compare.downgrade();
            popup.connect_show(move |popup| {
                if let Some(selector) = selector.upgrade() {
                    popup.set_width_request(selector.width());
                }
            });
        }
        child = widget.next_sibling();
    }
    compare.update_property(&[gtk::accessible::Property::Label(label)]);
    compare
}

// Snapper undo runs from the old version to the new one. Zero is the live system.
fn ordered_versions(left: u32, right: u32) -> Option<(u32, u32)> {
    if left == right || left == 0 { return None; }
    Some(if right != 0 && right < left { (right, left) } else { (left, right) })
}

fn comparison_selectors(ui: &Rc<Ui>, st: &Rc<RefCell<Browser>>, v: &View, recompare: &Rc<dyn Fn()>, snapshots: &[Snapshot]) {
    let labels: Vec<_> = snapshots.iter().map(comparison_label).collect();
    let mut names: Vec<_> = labels.iter().map(String::as_str).collect();
    v.source.set_model(Some(&gtk::StringList::new(&names)));
    names.insert(0, crate::i18n::tr("Current system"));
    v.compare.set_model(Some(&gtk::StringList::new(&names)));
    let ids: Vec<_> = std::iter::once(0).chain(snapshots.iter().map(|s| s.number)).collect();
    // Only the name: the button has a single line
    let titles: Vec<String> = names.iter().map(|n| n.lines().next().unwrap_or("").to_string()).collect();
    let left = v.source.downgrade();
    let right = v.compare.downgrade();
    let shown = v.versions.clone().map(|l| l.downgrade());
    let select = {
        let ids = ids.clone();
        let (left, right) = (left.clone(), right.clone());
        move |a, b| {
            let (Some(left), Some(right)) = (left.upgrade(), right.upgrade()) else { return };
            let index = |id| ids.iter().position(|&n| n == id).map(|pos| pos as u32);
            if let (Some(i), Some(j)) = (index(a), index(b)) {
                left.set_selected(i - 1);
                right.set_selected(j);
                for (label, index) in shown.iter().zip([i, j]) {
                    if let Some(label) = label.upgrade() {
                        label.set_label(&titles[index as usize]);
                    }
                }
            }
        }
    };
    select(st.borrow().a, st.borrow().b);
    let (st, recompare) = (st.clone(), recompare.clone());
    let weak_ui = Rc::downgrade(ui);
    let updating = Rc::new(std::cell::Cell::new(false));
    let changed = move |_: &gtk::DropDown| {
        if updating.get() { return; }
        let (Some(left), Some(right)) = (left.upgrade(), right.upgrade()) else { return };
        let (Some(&a), Some(&b)) = (ids.get(left.selected() as usize + 1), ids.get(right.selected() as usize)) else { return };
        let old = { let s = st.borrow(); (s.a, s.b) };
        let pair = ordered_versions(a, b).unwrap_or(old);
        updating.set(true);
        select(pair.0, pair.1);
        updating.set(false);
        if pair != old {
            let mut s = st.borrow_mut();
            (s.a, s.b) = pair;
            drop(s);
            if let Some(ui) = weak_ui.upgrade() {
                ui.mark_open(Some(pair.0));
            }
            recompare();
        }
    };
    v.source.connect_selected_notify(changed.clone());
    v.compare.connect_selected_notify(changed);
}

#[cfg(test)]
mod selector_tests {
    #[test]
    fn compares_distinct_snapshots_in_time_order() {
        use super::ordered_versions;
        assert_eq!(ordered_versions(12, 0), Some((12, 0)));
        assert_eq!(ordered_versions(12, 13), Some((12, 13)));
        assert_eq!(ordered_versions(13, 12), Some((12, 13)));
        assert_eq!(ordered_versions(12, 12), None);
        assert_eq!(ordered_versions(0, 12), None);
    }
}
