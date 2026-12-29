//! How much of the contents of a file changed between two versions, and where.
//! It works with any kind of file: it compares blocks, not lines.
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::i18n::tr;

/// The bar is part of the row above it: no line between them.
pub(crate) const CSS: &str = "
row.with-bar { border-bottom: none; }
";

/// Largest piece that is compared.
const BLOCK: u64 = 4096;
/// Up to this size it is compared without asking.
const SMALL: u64 = 64 << 20;

/// What is known of a comparison in progress.
#[derive(Debug, PartialEq)]
pub(crate) struct Tally {
    pub total: u64,
    /// Bytes of each piece compared: the smaller the file, the smaller they are
    pub piece: u64,
    /// Next piece to compare
    next: u64,
    /// Bytes in the pieces that differ
    changed: u64,
    /// One bit per piece, from the lowest: whether it differs
    bits: Vec<u8>,
    /// Which files they were: each response opens them again
    versions: Vec<u8>,
}

impl Tally {
    pub fn new() -> Self {
        Self { total: 0, piece: 1, next: 0, changed: 0, bits: Vec::new(), versions: Vec::new() }
    }

    fn blocks(&self) -> u64 {
        self.total.div_ceil(self.piece)
    }

    fn finished(&self) -> bool {
        self.next >= self.blocks()
    }

    /// Adds a response of the helper: the size, that of each piece, which files they were and one bit per piece from `next`.
    pub fn add(&mut self, response: &[u8]) -> Option<()> {
        let (size, bits) = response.split_first_chunk::<8>()?;
        let (piece, bits) = bits.split_first_chunk::<8>()?;
        let (versions, bits) = bits.split_first_chunk::<80>()?;
        let (total, piece) = (u64::from_le_bytes(*size), u64::from_le_bytes(*piece));
        if !(1..=BLOCK).contains(&piece) {
            return None;
        }
        // One of the files has been written or replaced: the pieces are not of the same ones
        if self.next > 0 && ((total, piece) != (self.total, self.piece) || versions[..] != self.versions) {
            return None;
        }
        self.versions = versions.to_vec();
        (self.total, self.piece) = (total, piece);
        let blocks = self.blocks();
        let count = (bits.len() as u64 * 8).min(blocks - self.next.min(blocks));
        if count == 0 && !self.finished() {
            return None;
        }
        for i in 0..count {
            if bits[(i / 8) as usize] >> (i % 8) & 1 == 1 {
                let block = self.next + i;
                self.changed += self.piece.min(total - block * self.piece);
            }
        }
        // Every answer but the last one has whole bytes
        self.bits.extend_from_slice(&bits[..count.div_ceil(8) as usize]);
        self.next += count;
        Some(())
    }

    /// How much changed between two places of the file, from 0 to 1.
    pub fn share(&self, from: u64, to: u64) -> f64 {
        let piece = self.piece;
        // Each piece belongs to only one of several consecutive ranges, unless they are smaller
        let (first, last) = if to.saturating_sub(from) >= piece { (from.div_ceil(piece), to.div_ceil(piece)) } else { (from / piece, from / piece + 1) };
        let last = last.min(self.blocks());
        if first >= last {
            return 0.0;
        }
        let bit = |block: u64| self.bits.get((block / 8) as usize).map_or(0, |byte| u64::from(byte >> (block % 8) & 1));
        let (start, end) = (first.next_multiple_of(8).min(last), (last / 8 * 8).max(first));
        let changed = if start < end {
            let known = |block: u64| ((block / 8) as usize).min(self.bits.len());
            let whole: u64 = self.bits[known(start)..known(end)].iter().map(|byte| u64::from(byte.count_ones())).sum();
            whole + (first..start).chain(end..last).map(bit).sum::<u64>()
        } else {
            (first..last).map(bit).sum()
        };
        changed as f64 / (last - first) as f64
    }

    /// Where the changes between two places of the file start and end.
    pub fn changed_within(&self, from: u64, to: u64) -> Option<(u64, u64)> {
        let first = from / self.piece;
        // A range within a piece is that piece
        let last = to.div_ceil(self.piece).max(first + 1).min(self.blocks());
        let differs = |piece: &u64| self.bits.get((piece / 8) as usize).is_some_and(|byte| byte >> (piece % 8) & 1 == 1);
        let start = (first..last).find(differs)?;
        let end = (start..last).rev().find(differs)? + 1;
        Some((start * self.piece, (end * self.piece).min(self.total)))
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
                    Some(m) => crate::browser::mount_for_read(&m.proxy, &m.config, &m.shown, &m.numbers).await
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

async fn compare_from(paths: &[PathBuf; 2], block: u64) -> Result<Vec<u8>, String> {
    let next = block.to_string();
    let args = [paths[0].as_os_str(), paths[1].as_os_str(), next.as_ref()];
    let mut response = Vec::new();
    crate::admin::request("blocks", &args, |line| response = line.to_vec()).await.map_err(|e| crate::snapper::explain(&e))?;
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(total: u64, bits: &[u8]) -> Vec<u8> {
        [&total.to_le_bytes()[..], &BLOCK.to_le_bytes(), &[0; 80], bits].concat()
    }

    #[test]
    fn counts_bytes_and_places() {
        let mut t = Tally::new();
        // Two blocks and a bit: the last one is short
        t.add(&response(2 * BLOCK + 10, &[0b101])).unwrap();
        assert!(t.finished());
        assert_eq!(t.changed, BLOCK + 10);
        assert_eq!([0, BLOCK, 2 * BLOCK].map(|at| t.share(at, at + 5)), [1.0, 0.0, 1.0]);
        // A small one, byte by byte
        let mut t = Tally::new();
        t.add(&[&9u64.to_le_bytes()[..], &1u64.to_le_bytes(), &[0; 80], &[0b1000_0100, 1]].concat()).unwrap();
        assert_eq!((t.finished(), t.changed, t.share(2, 3), t.share(3, 4), t.share(7, 9)), (true, 3, 1.0, 0.0, 1.0));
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
        // Not with a part of other files, although they are as big
        let mut other = response(blocks * BLOCK, &[0xff]);
        other[20] = 1;
        assert!(t.add(&other).is_none());
        t.add(&response(blocks * BLOCK, &[0xff])).unwrap();
        assert!(t.finished());
        assert_eq!(t.changed, 8 * BLOCK);
        assert_eq!(t.share(0, 8192 * BLOCK), 0.0);
        assert_eq!(t.share(8190 * BLOCK, 8194 * BLOCK), 0.5);
        assert_eq!(t.share(8184 * BLOCK, t.total), 0.5);
        // Consecutive ranges, of any size, count each block once
        for size in [BLOCK, 3 * BLOCK + 7, 100 * BLOCK + 1] {
            let count: f64 = (0..t.total.div_ceil(size)).map(|i| {
                let (from, to) = (i * size, (i + 1) * size);
                t.share(from, to) * (to.div_ceil(BLOCK).min(t.blocks()) - from.div_ceil(BLOCK).min(t.blocks())) as f64
            }).sum();
            assert_eq!(count.round(), 8.0, "{size}");
        }
        assert!(t.summary().starts_with("<1%"));
        // All of it: every piece is full
        let mut t = Tally::new();
        t.add(&response(1000 * BLOCK, &[0xff; 125])).unwrap();
        assert_eq!(t.share(0, t.total), 1.0);
        assert!(t.summary().starts_with("100%"));
    }

    #[test]
    fn bad_or_changing_answers_are_errors() {
        let mut t = Tally::new();
        assert_eq!(t.add(&[1, 2]), None);
        assert_eq!(t.add(&[[1; 8], [0; 8]].concat()), None);
        // Says there is something and brings nothing: it would never end
        assert_eq!(t.add(&response(BLOCK, &[])), None);
        let mut t = Tally::new();
        t.add(&response(9000 * BLOCK, &[0; 1024])).unwrap();
        assert_eq!(t.add(&response(9001 * BLOCK, &[0; 101])), None);
    }
}
