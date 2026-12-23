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
    compare: gtk::DropDown,
    search_entry: gtk::SearchEntry,
    search_bar: gtk::SearchBar,
    header_title: adw::WindowTitle,
    view: adw::ToolbarView,
    page: adw::NavigationPage,
}

/// The selection bar at the bottom.
struct SelectionBar {
    bar: gtk::ActionBar,
    restore: gtk::Button,
    clear: gtk::Button,
    all: gtk::Button,
    /// The view, once built: the bar is revealed when something is selected
    view: Rc<RefCell<Option<adw::ToolbarView>>>,
    update: Rc<dyn Fn()>,
}

pub(crate) fn push_detail(ui: &Rc<Ui>, cfg: &str, pre: &Snapshot, post: &Option<Snapshot>) {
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
    let separate_mounts = ui.configs.borrow().iter().find(|c| c.name == cfg)
        .and_then(|c| c.attrs.get("FSTYPE")).is_some_and(|f| f != "btrfs");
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
        path: "/".into(),
        filter: None,
        show_unchanged: true,
        query: String::new(),
        entries: Vec::new(),
        generation: 0,
        list_generation: 0,
        shown_generation: 0,
        listed_for: 0,
        busy: false,
        loaded_once: false,
        selected: Default::default(),
        on_restored: None,
    }));

    let sel = selection_bar(&st);
    let v = build_view(ui, &st, &sel, pre, post);
    let refresh = painter(ui, &st, &v);
    let recompare = comparer(&st, &proxy, &v, &refresh, &sel.update, subvolume, separate_mounts);
    st.borrow_mut().on_restored = Some(Rc::downgrade(&recompare));
    *sel.view.borrow_mut() = Some(v.view.clone());
    connect_selection(ui, &st, &sel, &refresh);
    connect_navigation(ui, &st, &v, &refresh);
    let actions = detail_actions(ui, &st, &proxy, &v, &refresh, cfg, pre, post);
    v.page.insert_action_group("detail", Some(&actions));

    // Keep the details visible if the sidebar collapses.
    ui.split.set_show_content(true);
    ui.content_nav.push(&v.page);
    recompare();
    comparison_selector(&st, &proxy, &v, &recompare, cfg, pre.number, b);
}

/// The selection bar, created first because the list updates it.
fn selection_bar(st: &Rc<RefCell<Browser>>) -> SelectionBar {
    let sel_label = gtk::Label::builder()
        .label(crate::i18n::tr("Nothing selected"))
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .xalign(0.0)
        .build();
    let sel_restore = gtk::Button::builder()
        .label(crate::i18n::tr("Restore…"))
        .sensitive(false)
        .css_classes(["destructive-action"])
        .build();
    let sel_clear = gtk::Button::builder()
        .icon_name("edit-clear-all-symbolic")
        .tooltip_text(crate::i18n::tr("Deselect"))
        .build();
    let sel_all = gtk::Button::builder()
        .icon_name("edit-select-all-symbolic")
        .tooltip_text(crate::i18n::tr("Select everything shown"))
        .build();
    let sel_bar = gtk::ActionBar::new();
    // [count] … [select all] [deselect] [restore]
    sel_bar.pack_start(&sel_label);
    sel_bar.pack_end(&sel_restore);
    sel_bar.pack_end(&sel_clear);
    sel_bar.pack_end(&sel_all);
    // The view is created further down; the bar is shown as soon as there is a selection.
    let sel_view: Rc<RefCell<Option<adw::ToolbarView>>> = Rc::default();
    let update_sel: Rc<dyn Fn()> = {
        let (st, sel_label, sel_restore, sel_view) = (st.clone(), sel_label.clone(), sel_restore.clone(), sel_view.clone());
        Rc::new(move || {
            let n = st.borrow().selected.len();
            if let Some(v) = sel_view.borrow().as_ref() {
                v.set_reveal_bottom_bars(n > 0);
            }
            sel_label.set_text(&match n {
                0 => crate::i18n::tr("Nothing selected").to_string(),
                n => crate::trnf!("{n} item selected", "{n} items selected", n, n = n),
            });
            sel_restore.set_sensitive(n > 0);
        })
    };
    SelectionBar { bar: sel_bar, restore: sel_restore, clear: sel_clear, all: sel_all, view: sel_view, update: update_sel }
}

/// The page: list, path bar, search, header and menu.
fn build_view(ui: &Rc<Ui>, st: &Rc<RefCell<Browser>>, sel: &SelectionBar, pre: &Snapshot, post: &Option<Snapshot>) -> View {
    let update_sel = sel.update.clone();
    // ── List ──
    let model = gtk::StringList::new(&[]);
    let factory = gtk::SignalListItemFactory::new();
    {
        let (st, ui, update_sel) = (st.clone(), ui.clone(), update_sel.clone());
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
                attach_entry_menu(&w, &ui, &st, e, generation);
                // Selection circle for items with changes (their own or inside).
                // Unchanged items get a disabled one, so every row keeps the
                // same indentation and they still stand apart.
                if e.status.is_none() && e.counts.total() == 0 {
                    let check = gtk::CheckButton::builder()
                        .valign(gtk::Align::Center)
                        .css_classes(["selection-mode"])
                        .sensitive(false)
                        .build();
                    w.prepend(&check);
                } else {
                    let check = gtk::CheckButton::builder()
                        .valign(gtk::Align::Center)
                        .tooltip_text(crate::i18n::tr("Select"))
                        .css_classes(["selection-mode"])
                        .active(s.selected.contains(&e.path))
                        .build();
                    check.update_property(&[gtk::accessible::Property::Label(&crate::trf!("Select {arg0}", arg0 = changes::display_marked(&e.path)))]);
                    let (st, update_sel, path) = (st.clone(), update_sel.clone(), e.path.clone());
                    check.connect_toggled(move |c| {
                        if c.is_active() {
                            st.borrow_mut().selected.insert(path.clone());
                        } else {
                            st.borrow_mut().selected.remove(&path);
                        }
                        update_sel();
                    });
                    w.prepend(&check);
                }
                item.set_child(Some(&w));
            }
        });
    }
    let list = gtk::ListView::builder()
        .model(&gtk::NoSelection::new(Some(model.clone())))
        .factory(&factory)
        .single_click_activate(true)
        .css_classes(["navigation-sidebar"])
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
    let crumbs_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::External)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .hexpand(true)
        .child(&crumbs)
        .build();
    let compare = gtk::DropDown::builder()
        .factory(&comparison_factory(false))
        .list_factory(&comparison_factory(true))
        .tooltip_text(crate::i18n::tr("Compare with"))
        .sensitive(false)
        .build();
    // Take the real size when opening, also after resizing the window.
    let mut child = compare.first_child();
    while let Some(widget) = child {
        if let Some(popup) = widget.downcast_ref::<gtk::Popover>() {
            let selector = compare.downgrade();
            popup.connect_show(move |popup| {
                if let Some(selector) = selector.upgrade() {
                    popup.set_width_request(selector.width());
                }
            });
            break;
        }
        child = widget.next_sibling();
    }
    let pathbar = gtk::Box::builder()
        .spacing(6)
        .margin_start(6)
        .margin_end(6)
        .margin_top(6)
        .margin_bottom(6)
        .build();
    pathbar.append(&up_btn);
    pathbar.append(&crumbs_scroll);
    pathbar.append(&compare);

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
        .tooltip_text(crate::i18n::tr("More"))
        .popover(&crate::menu::popover(&detail_menu()))
        .build();
    let search_btn = gtk::ToggleButton::builder()
        .icon_name("system-search-symbolic")
        .tooltip_text(crate::i18n::tr("Search (Ctrl+F)"))
        .build();
    search_btn
        .bind_property("active", &search_bar, "search-mode-enabled")
        .bidirectional()
        .build();

    let header = adw::HeaderBar::new();
    // The title always says what is being compared (it changes with “Compare with”)
    let header_title = adw::WindowTitle::new(&numbers_label(pre, post), &title_of(pre, post));
    header.set_title_widget(Some(&header_title));
    let nav = ui.content_nav.downgrade();
    crate::window::back_button(&header, move || {
        if let Some(nav) = nav.upgrade() {
            nav.pop();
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
    view.add_bottom_bar(&sel.bar);
    view.set_reveal_bottom_bars(false);
    view.set_content(Some(&stack));
    let page = adw::NavigationPage::new(&view, &numbers_label(pre, post));
    search_bar.set_key_capture_widget(Some(&page));
    View {
        model, list, stack, status, stage, up_btn, crumbs, crumbs_scroll, compare,
        search_entry, search_bar, header_title, view, page,
    }
}

/// The ⋮ menu of the page.
fn detail_menu() -> gio::Menu {
    let menu = gio::Menu::new();
    let s1 = gio::Menu::new();
    let s0 = gio::Menu::new();
    crate::menu::append(&s0, crate::i18n::tr("Changelog"), "detail.history", "view-list-bullet-symbolic");
    menu.append_section(None, &s0);
    crate::menu::append(&s1, crate::i18n::tr("Properties of this folder"), "detail.folder-props", "document-properties-symbolic");
    crate::menu::append(&s1, crate::i18n::tr("Explore in Files"), "detail.open", "folder-symbolic");
    menu.append_section(None, &s1);
    let s2 = gio::Menu::new();
    s2.append(Some(crate::i18n::tr("All changes")), Some("detail.filter::all"));
    s2.append(Some(crate::i18n::tr("New only")), Some("detail.filter::created"));
    s2.append(Some(crate::i18n::tr("Modified only")), Some("detail.filter::modified"));
    s2.append(Some(crate::i18n::tr("Deleted only")), Some("detail.filter::deleted"));
    s2.append(Some(crate::i18n::tr("Show unchanged files")), Some("detail.show-unchanged"));
    menu.append_section(Some(crate::i18n::tr("Show")), &s2);
    let s4 = gio::Menu::new();
    crate::menu::append(&s4, crate::i18n::tr("Restore items shown…"), "detail.restore", "edit-undo-symbolic");
    crate::menu::append(&s4, crate::i18n::tr("Restore the entire snapshot…"), "detail.restore-all", "edit-undo-symbolic");
    crate::menu::append(&s4, crate::i18n::tr("Delete snapshot…"), "detail.delete", "user-trash-symbolic");
    menu.append_section(None, &s4);
    menu
}

/// Paints the current folder (or the search results). The listing (disk
/// reads included) is computed on another thread; here the result is only
/// applied if it is still the latest request.
fn painter(ui: &Rc<Ui>, st: &Rc<RefCell<Browser>>, v: &View) -> Rc<dyn Fn()> {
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
                        let mut acc = String::new();
                        let comps: Vec<&str> = path.split('/').filter(|c| !c.is_empty()).collect();
                        for (i, comp) in std::iter::once("").chain(comps.iter().copied()).enumerate() {
                            if i > 0 {
                                acc.push('/');
                                acc.push_str(comp);
                                crumbs.append(&gtk::Label::builder().label("/").css_classes(["dim-label"]).build());
                            }
                            let last = i == comps.len();
                            let btn = gtk::Button::builder().css_classes(["flat"]).build();
                            if i == 0 {
                                btn.set_icon_name("drive-harddisk-symbolic");
                                btn.set_tooltip_text(Some(crate::i18n::tr("Subvolume root")));
                            } else {
                                let label = gtk::Label::new(Some(&changes::display(comp)));
                                if last {
                                    label.add_css_class("heading");
                                }
                                btn.set_child(Some(&label));
                            }
                            let target = if i == 0 { "/".to_string() } else { acc.clone() };
                            let (st, weak_refresh) = (st.clone(), weak_refresh.clone());
                            btn.connect_clicked(move |_| {
                                st.borrow_mut().path = target.clone();
                                if let Some(r) = weak_refresh.borrow().as_ref().and_then(|w| w.upgrade()) {
                                    r();
                                }
                            });
                            crumbs.append(&btn);
                        }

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
    let (stack, status, stage, header_title) = (&v.stack, &v.status, v.stage.clone(), &v.header_title);
    {
        let (st, proxy, stack, status, refresh, subvolume) =
            (st.clone(), proxy.clone(), stack.clone(), status.clone(), refresh.clone(), subvolume.clone());
        let update_sel = update_sel.clone();
        let header_title = header_title.clone();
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
            header_title.set_title(&if b == 0 { crate::trf!("#{a} → current", a = a) } else { format!("#{a} → #{b}") });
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
                            proxy.get_mount_point(&cfg, n).await.ok()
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

/// Select everything shown, deselect, and restore the selection.
fn connect_selection(ui: &Rc<Ui>, st: &Rc<RefCell<Browser>>, sel: &SelectionBar, refresh: &Rc<dyn Fn()>) {
    let (sel_all, sel_clear, sel_restore, update_sel) = (&sel.all, &sel.clear, &sel.restore, &sel.update);
    {
        // Everything visible now (the current folder or the results) that has changes
        let (st, refresh, update_sel) = (st.clone(), refresh.clone(), update_sel.clone());
        sel_all.connect_clicked(move |_| {
            {
                let mut s = st.borrow_mut();
                let paths: Vec<String> = s
                    .entries
                    .iter()
                    .filter(|e| e.status.is_some() || e.counts.total() > 0)
                    .map(|e| e.path.clone())
                    .collect();
                s.selected.extend(paths);
            }
            update_sel();
            refresh();
        });
    }
    {
        let (st, refresh, update_sel) = (st.clone(), refresh.clone(), update_sel.clone());
        sel_clear.connect_clicked(move |_| {
            st.borrow_mut().selected.clear();
            update_sel();
            refresh();
        });
    }
    {
        let (ui, st, refresh, update_sel) = (ui.clone(), st.clone(), refresh.clone(), update_sel.clone());
        sel_restore.connect_clicked(move |_| {
            let (paths, n) = {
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
                (all.into_iter().collect::<Vec<_>>(), s.selected.len())
            };
            let _ = n;
            let scope = crate::i18n::tr("selected").to_string();
            let (st2, refresh, update_sel) = (st.clone(), refresh.clone(), update_sel.clone());
            let clear: Rc<dyn Fn()> = Rc::new(move || {
                st2.borrow_mut().selected.clear();
                update_sel();
                refresh();
            });
            let generation = st.borrow().listed_for;
            confirm_restore_then(&ui, &st, generation, paths, scope, Some(clear));
        });
    }
}

/// Opening entries, going up, the keyboard shortcuts and the search.
fn connect_navigation(ui: &Rc<Ui>, st: &Rc<RefCell<Browser>>, v: &View, refresh: &Rc<dyn Fn()>) {
    let (list, up_btn, search_entry, search_bar, page) = (&v.list, &v.up_btn, &v.search_entry, &v.search_bar, &v.page);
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
                push_props(&ui, &st, &e.path, e.status, generation);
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
        let (st, refresh) = (st.clone(), refresh.clone());
        move || {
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
    refresh: &Rc<dyn Fn()>, cfg: &str, pre: &Snapshot, post: &Option<Snapshot>,
) -> gio::SimpleActionGroup {
    let target = post.as_ref().map(|p| p.number).unwrap_or(pre.number);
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
                push_props(&ui, &st, &path, status, generation);
            }),
        );
    }
    {
        let (ui, cfg, pre, post) = (ui.clone(), cfg.to_string(), pre.clone(), post.clone());
        add("properties", Box::new(move || settings::snapshot_properties_dialog(&ui, &cfg, &pre, &post)));
    }
    {
        let (ui, cfg, pre, post, st) = (ui.clone(), cfg.to_string(), pre.clone(), post.clone(), st.clone());
        add("delete", Box::new(move || {
            // snapperd is still reading the snapshot for this comparison, or
            // (LVM) the app has it mounted to list a folder
            if st.borrow().busy || st.borrow().shown_generation != st.borrow().list_generation {
                return ui.toast(crate::i18n::tr("Wait for the comparison to load"));
            }
            confirm_delete(&ui, &cfg, &pre, &post)
        }));
    }
    {
        let (ui, cfg, proxy, st) = (ui.clone(), cfg.to_string(), proxy.clone(), st.clone());
        add(
            "open",
            Box::new(move || {
                let (ui, cfg, proxy) = (ui.clone(), cfg.clone(), proxy.clone());
                let path = st.borrow().path.clone();
                glib::spawn_future_local(async move {
                    match proxy.mount_snapshot(&cfg, target, true).await {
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
        let (ui, st) = (ui.clone(), st.clone());
        add("restore-all", Box::new(move || restore_all_dialog(&ui, &st)));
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

/// The “Compare with” selector, filled once the snapshot list is read.
fn comparison_selector(
    st: &Rc<RefCell<Browser>>, proxy: &SnapperProxy<'static>, v: &View, recompare: &Rc<dyn Fn()>,
    cfg: &str, base: u32, b: u32,
) {
    let compare = v.compare.clone();
    let (st, proxy, cfg, recompare) = (st.clone(), proxy.clone(), cfg.to_string(), recompare.clone());
    glib::spawn_future_local(async move {
        let Ok(mut snaps) = proxy.list_snapshots(&cfg).await else { return };
        snaps.retain(|s| s.number != 0 && s.number != base);
        snaps.sort_by_key(|snapshot| std::cmp::Reverse(snapshot.number));
        let mut targets = vec![0u32];
        let mut labels = vec![crate::i18n::tr("Current system").to_string()];
        for s in &snaps {
            targets.push(s.number);
            labels.push(comparison_label(s));
        }
        let strs: Vec<&str> = labels.iter().map(String::as_str).collect();
        compare.set_model(Some(&gtk::StringList::new(&strs)));
        let current = if st.borrow().b == 0 { st.borrow().a } else { st.borrow().b };
        let initial = if b == 0 { 0 } else { current };
        compare.set_selected(targets.iter().position(|&t| t == initial).unwrap_or(0) as u32);
        compare.set_sensitive(true);
        compare.connect_selected_notify(move |dd| {
            let Some(&t) = targets.get(dd.selected() as usize) else { return };
            {
                let mut s = st.borrow_mut();
                // The old one always first; 0 (current system) is the newest.
                (s.a, s.b) = if t != 0 && t < base { (t, base) } else { (base, t) };
            }
            recompare();
        });
    });
}
