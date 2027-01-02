//! How much of the contents of a file changed between two versions, and where.
//! It works with any kind of file: it compares blocks, not lines.
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::i18n::tr;
use crate::tally::{compare_from, Tally, SMALL};

/// The bar is part of the row above it: no line between them.
pub(crate) const CSS: &str = "
row.with-bar { border-bottom: none; }
";

/// The snapshots that the files are read from: checked before, and mounted meanwhile (LVM).
#[derive(Clone)]
pub(crate) struct Mounts {
    pub proxy: crate::snapper::SnapperProxy<'static>,
    pub config: String,
    pub shown: crate::snapper::Shown,
    pub numbers: Vec<u32>,
}

/// Adds to `group` how much of the file changed. `size`: the longest of both versions.
pub(crate) fn add_row(group: &adw::PreferencesGroup, paths: [PathBuf; 2], size: u64, mounts: Option<Mounts>) {
    let row = adw::ActionRow::builder()
        .title(tr("Contents"))
        .use_markup(false)
        .css_classes(["property", "with-bar"])
        .build();
    let button = gtk::Button::builder().label(tr("Compare")).valign(gtk::Align::Center).build();
    row.add_suffix(&button);
    group.add(&row);

    let tally = Rc::new(RefCell::new(Tally::new()));
    let bar = crate::filemap::FileMap::new(tally.clone());
    bar.set_margin_bottom(8);
    bar.set_margin_start(12);
    bar.set_margin_end(12);
    let bar_row = adw::PreferencesRow::builder().activatable(false).child(&bar).visible(false).build();
    bar_row.add_controller(bar.keys());
    group.add(&bar_row);

    // A click while it compares stops it; closing the panel does too
    let run = Rc::new(Cell::new(0u32));
    let start = {
        let (row, button, bar, bar_row) = (row.downgrade(), button.downgrade(), bar.downgrade(), bar_row.downgrade());
        move || {
            let id = run.get() + 1;
            run.set(id);
            if id.is_multiple_of(2) {
                if let (Some(row), Some(button), Some(bar_row)) = (row.upgrade(), button.upgrade(), bar_row.upgrade()) {
                    row.set_subtitle("");
                    button.set_label(tr("Compare"));
                    bar_row.set_visible(false);
                }
                return;
            }
            tally.replace(Tally::new());
            if let Some(bar) = bar.upgrade() {
                bar.hide_indicator();
            }
            if let Some(button) = button.upgrade() {
                button.set_label(tr("Stop"));
            }
            let (row, button, bar, bar_row) = (row.clone(), button.clone(), bar.clone(), bar_row.clone());
            let (paths, mounts, tally, run) = (paths.clone(), mounts.clone(), tally.clone(), run.clone());
            glib::spawn_future_local(async move {
                // The panel is still open and nobody stopped it
                let current = || row.upgrade().filter(|r| r.root().is_some() && run.get() == id);
                let mounted = match &mounts {
                    Some(m) => crate::mounting::mount_for_read(&m.proxy, &m.config, &m.shown, &m.numbers).await
                        .map_err(|e| crate::snapper::describe_error(&e)),
                    None => Ok(Vec::new()),
                };
                let result = match &mounted {
                    Err(e) => Err(e.clone()),
                    Ok(_) => loop {
                        let Some(row) = current() else { break Ok(()) };
                        let from = tally.borrow().next;
                        let part = match compare_from(&paths, from).await {
                            Ok(part) => part,
                            Err(e) => break Err(e),
                        };
                        // Each part opens the files again
                        if let Some(m) = &mounts {
                            let same = async { m.shown.only(&m.numbers)?.check(&m.proxy, &m.config).await };
                            if let Err(e) = same.await {
                                break Err(crate::snapper::describe_error(&e));
                            }
                        }
                        // Stopped while it was read: what is counted now may be of another run
                        if current().is_none() {
                            break Ok(());
                        }
                        if tally.borrow_mut().add(&part).is_none() {
                            break Err(crate::snapper::explain("refused\0changed"));
                        }
                        let t = tally.borrow();
                        if t.finished() {
                            break Ok(());
                        }
                        row.set_subtitle(&format!("{} {}%", tr("Comparing…"), t.next * 100 / t.blocks()));
                        if let (Some(bar), Some(bar_row)) = (bar.upgrade(), bar_row.upgrade()) {
                            bar_row.set_visible(true);
                            bar.queue_draw();
                        }
                    },
                };
                if let (Some(m), Ok(mounted)) = (&mounts, mounted) {
                    crate::mounting::release(&m.proxy, &m.config, mounted).await;
                }
                let Some(row) = current() else { return };
                run.set(id + 1);
                let (Some(button), Some(bar), Some(bar_row)) = (button.upgrade(), bar.upgrade(), bar_row.upgrade()) else { return };
                match result {
                    Ok(()) => {
                        let t = tally.borrow();
                        row.set_subtitle(&t.summary());
                        button.set_visible(false);
                        if t.changed > 0 {
                            crate::widgets::mark_changed(&row);
                        }
                        bar_row.set_visible(t.changed > 0);
                        bar.queue_draw();
                        drop(t);
                        bar.show_indicator();
                    }
                    Err(e) => {
                        tally.replace(Tally::new());
                        row.set_subtitle(crate::privileged::display_error(&e));
                        button.set_label(tr("Compare"));
                        bar_row.set_visible(false);
                    }
                }
            });
        }
    };
    let start = Rc::new(start);
    if size <= SMALL {
        // Once it is on screen
        let start = start.clone();
        let once = Cell::new(false);
        row.connect_map(move |_| {
            if !once.replace(true) {
                start();
            }
        });
    }
    button.connect_clicked(move |_| start());
}
