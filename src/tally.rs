//! How much of a file is different from another one, and where.

use std::path::PathBuf;

use gtk::glib;

use crate::i18n::tr;

/// Largest piece that is compared.
pub(crate) const BLOCK: u64 = 4096;

/// Up to this size it is compared without asking.
pub(crate) const SMALL: u64 = 64 << 20;

/// What is known of a comparison in progress.
#[derive(Debug, PartialEq)]
pub(crate) struct Tally {
    pub(crate) total: u64,
    /// Bytes of each piece compared: the smaller the file, the smaller they are
    pub(crate) piece: u64,
    /// Next piece to compare
    pub(crate) next: u64,
    /// Bytes in the pieces that differ
    pub(crate) changed: u64,
    /// One bit per piece, from the lowest: whether it differs
    pub(crate) bits: Vec<u8>,
    /// Which files they were: each response opens them again
    pub(crate) versions: Vec<u8>,
}

impl Tally {
    pub(crate) fn new() -> Self {
        Self { total: 0, piece: 1, next: 0, changed: 0, bits: Vec::new(), versions: Vec::new() }
    }

    pub(crate) fn blocks(&self) -> u64 {
        self.total.div_ceil(self.piece)
    }

    pub(crate) fn finished(&self) -> bool {
        self.next >= self.blocks()
    }

    /// Adds a response of the helper: the size, that of each piece, which files they were and one bit per piece from `next`.
    pub(crate) fn add(&mut self, response: &[u8]) -> Option<()> {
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
    pub(crate) fn share(&self, from: u64, to: u64) -> f64 {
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
    pub(crate) fn changed_within(&self, from: u64, to: u64) -> Option<(u64, u64)> {
        let first = from / self.piece;
        // A range within a piece is that piece
        let last = to.div_ceil(self.piece).max(first + 1).min(self.blocks());
        let differs = |piece: &u64| self.bits.get((piece / 8) as usize).is_some_and(|byte| byte >> (piece % 8) & 1 == 1);
        let start = (first..last).find(differs)?;
        let end = (start..last).rev().find(differs)? + 1;
        Some((start * self.piece, (end * self.piece).min(self.total)))
    }

    pub(crate) fn summary(&self) -> String {
        if self.changed == 0 {
            return tr("No changes to this item").into();
        }
        let percent = self.changed as f64 * 100.0 / self.total as f64;
        let percent = if percent < 1.0 { "<1".into() } else if self.changed < self.total { format!("{:.0}", percent.min(99.0)) } else { "100".into() };
        format!("{percent}% ({} / {})", glib::format_size(self.changed), glib::format_size(self.total))
    }
}

pub(crate) async fn compare_from(paths: &[PathBuf; 2], block: u64) -> Result<Vec<u8>, String> {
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
