//! How much of the contents of a file changed between two versions, and where.
//! It works with any kind of file: it compares blocks, not lines.
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::i18n::tr;

const BLOCK: u64 = 4096;
/// Pieces of the bar.
const PARTS: usize = 160;
/// Up to this size it is compared without asking.
const SMALL: u64 = 64 << 20;

/// What is known of a comparison in progress.
#[derive(Debug, PartialEq)]
struct Tally {
    total: u64,
    /// Next block to compare
    next: u64,
    /// Bytes in the blocks that differ
    changed: u64,
    /// Blocks that differ in each piece of the bar
    parts: Vec<u64>,
}

impl Tally {
    fn new() -> Self {
        Self { total: 0, next: 0, changed: 0, parts: vec![0; PARTS] }
    }

    fn blocks(&self) -> u64 {
        self.total.div_ceil(BLOCK)
    }

    fn finished(&self) -> bool {
        self.next >= self.blocks()
    }

    /// Adds a response of the helper: the size and one bit per block from `next`.
    fn add(&mut self, response: &[u8]) -> Option<()> {
        let (size, bits) = response.split_first_chunk::<8>()?;
        let total = u64::from_le_bytes(*size);
        // Another size: the file is being written, and the pieces no longer match
        if self.next > 0 && total != self.total {
            return None;
        }
        self.total = total;
        let blocks = self.blocks();
        let count = (bits.len() as u64 * 8).min(blocks - self.next.min(blocks));
        if count == 0 && !self.finished() {
            return None;
        }
        for i in 0..count {
            if bits[(i / 8) as usize] >> (i % 8) & 1 == 1 {
                let block = self.next + i;
                self.changed += BLOCK.min(total - block * BLOCK);
                self.parts[(block * PARTS as u64 / blocks) as usize] += 1;
            }
        }
        self.next += count;
        Some(())
    }

    /// How much of piece `i` changed, from 0 to 1.
    fn part(&self, i: usize) -> f64 {
        let (blocks, i, parts) = (self.blocks(), i as u64, PARTS as u64);
        if blocks == 0 {
            return 0.0;
        }
        if blocks <= parts {
            // Fewer blocks than pieces: each block takes several
            let block = i * blocks / parts;
            return if self.parts[(block * parts / blocks) as usize] > 0 { 1.0 } else { 0.0 };
        }
        let first = |i: u64| (i * blocks).div_ceil(parts);
        self.parts[i as usize] as f64 / (first(i + 1) - first(i)).max(1) as f64
    }

    fn summary(&self) -> String {
        if self.changed == 0 {
            return tr("No changes to this item").into();
        }
        let percent = self.changed as f64 * 100.0 / self.total as f64;
        let percent = if percent < 1.0 { "<1".into() } else if self.changed < self.total { format!("{:.0}", percent.min(99.0)) } else { "100".into() };
        format!("{percent}% ({} / {})", glib::format_size(self.changed), glib::format_size(self.total))
    }
}

/// Snapshots to mount while the files are read (LVM).
#[derive(Clone)]
pub(crate) struct Mounts {
    pub proxy: crate::snapper::SnapperProxy<'static>,
    pub config: String,
    pub numbers: Vec<u32>,
}

/// Adds to `group` how much of the file changed. `size`: the longest of both versions.
pub(crate) fn add_row(group: &adw::PreferencesGroup, paths: [PathBuf; 2], size: u64, mounts: Option<Mounts>) {
    let row = adw::ActionRow::builder()
        .title(tr("Contents"))
        .use_markup(false)
        .css_classes(["property"])
        .build();
    let button = gtk::Button::builder().label(tr("Compare")).valign(gtk::Align::Center).build();
    row.add_suffix(&button);
    group.add(&row);

    let tally = Rc::new(RefCell::new(Tally::new()));
    let bar = gtk::DrawingArea::builder()
        .content_height(14)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .css_classes(["warning"])
        .tooltip_text(tr("Changed"))
        .build();
    {
        let tally = tally.clone();
        bar.set_draw_func(move |bar, cr, width, height| {
            let (tally, color) = (tally.borrow(), bar.color());
            let (r, g, b) = (f64::from(color.red()), f64::from(color.green()), f64::from(color.blue()));
            cr.set_source_rgba(r, g, b, 0.15);
            let _ = cr.paint();
            let (step, height) = (f64::from(width) / PARTS as f64, f64::from(height));
            for i in 0..PARTS {
                let part = tally.part(i);
                if part > 0.0 {
                    // Even a single block has to be seen
                    cr.set_source_rgba(r, g, b, 0.4 + 0.6 * part);
                    cr.rectangle((i as f64 * step).floor(), 0.0, step.ceil(), height);
                    let _ = cr.fill();
                }
            }
        });
    }
    let bar_row = adw::PreferencesRow::builder().activatable(false).focusable(false).child(&bar).visible(false).build();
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
            if let Some(button) = button.upgrade() {
                button.set_label(tr("Stop"));
            }
            let (row, button, bar, bar_row) = (row.clone(), button.clone(), bar.clone(), bar_row.clone());
            let (paths, mounts, tally, run) = (paths.clone(), mounts.clone(), tally.clone(), run.clone());
            glib::spawn_future_local(async move {
                // The panel is still open and nobody stopped it
                let current = || row.upgrade().filter(|r| r.root().is_some() && run.get() == id);
                let mounted = match &mounts {
                    Some(m) => crate::browser::mount_for_read(&m.proxy, &m.config, &m.numbers).await
                        .map_err(|e| crate::snapper::describe_error(&e)),
                    None => Ok(Vec::new()),
                };
                let result = match &mounted {
                    Err(e) => Err(e.clone()),
                    Ok(_) => loop {
                        let Some(row) = current() else { break Ok(()) };
                        if let Err(e) = compare_next(&paths, &tally).await {
                            break Err(e);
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
                    crate::browser::release(&m.proxy, &m.config, mounted).await;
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
                            crate::props::mark_changed(&row);
                        }
                        bar_row.set_visible(t.changed > 0);
                        bar.queue_draw();
                    }
                    Err(e) => {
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

async fn compare_next(paths: &[PathBuf; 2], tally: &RefCell<Tally>) -> Result<(), String> {
    let next = tally.borrow().next.to_string();
    let args = [paths[0].as_os_str(), paths[1].as_os_str(), next.as_ref()];
    let mut response = Vec::new();
    crate::admin::request("blocks", &args, |line| response = line.to_vec()).await?;
    tally.borrow_mut().add(&response).ok_or_else(|| tr("Could not compare").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(total: u64, bits: &[u8]) -> Vec<u8> {
        [&total.to_le_bytes()[..], bits].concat()
    }

    #[test]
    fn counts_bytes_and_places() {
        let mut t = Tally::new();
        // Two blocks and a bit: the last one is short
        t.add(&response(2 * BLOCK + 10, &[0b101])).unwrap();
        assert!(t.finished());
        assert_eq!(t.changed, BLOCK + 10);
        assert_eq!((t.part(0), t.part(PARTS / 2), t.part(PARTS - 1)), (1.0, 0.0, 1.0));
        // Empty or identical files
        let mut t = Tally::new();
        t.add(&response(0, &[])).unwrap();
        assert!(t.finished());
        assert_eq!(t.summary(), "No changes to this item");
    }

    #[test]
    fn goes_on_where_it_was() {
        let blocks = 8192 + 8;
        let mut t = Tally::new();
        t.add(&response(blocks * BLOCK, &[0; 1024])).unwrap();
        assert_eq!((t.next, t.finished()), (8192, false));
        t.add(&response(blocks * BLOCK, &[0xff])).unwrap();
        assert!(t.finished());
        assert_eq!(t.changed, 8 * BLOCK);
        assert_eq!(t.part(0), 0.0);
        assert!(t.part(PARTS - 1) > 0.0 && t.part(PARTS - 1) < 1.0);
        assert!(t.summary().starts_with("<1%"));
        // All of it: every piece is full
        let mut t = Tally::new();
        t.add(&response(1000 * BLOCK, &[0xff; 125])).unwrap();
        assert!((0..PARTS).all(|i| t.part(i) == 1.0), "{:?}", (0..PARTS).map(|i| t.part(i)).collect::<Vec<_>>());
        assert!(t.summary().starts_with("100%"));
    }

    #[test]
    fn bad_or_changing_answers_are_errors() {
        let mut t = Tally::new();
        assert_eq!(t.add(&[1, 2]), None);
        // Says there is something and brings nothing: it would never end
        assert_eq!(t.add(&response(BLOCK, &[])), None);
        let mut t = Tally::new();
        t.add(&response(9000 * BLOCK, &[0; 1024])).unwrap();
        assert_eq!(t.add(&response(9001 * BLOCK, &[0; 101])), None);
    }
}
