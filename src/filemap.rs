//! The bar that shows where a file changed, with a ruler of positions below it and an indicator
//! that slides along it, tells the position and sticks to the edges of the changes.
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk, pango};

use crate::content::Tally;

/// Columns of the bar.
const COLUMNS: usize = 160;
const BAR: f32 = 14.0;
const TICK: f32 = 4.0;
/// Between the text of the indicator and the bar, and how much the indicator exceeds the bar
const GAP: f32 = 6.0;
const EXCESS: f32 = 3.0;
/// Pixels from which the edge of a change attracts the indicator
const REACH: f64 = 7.0;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct FileMap {
        pub(super) tally: OnceCell<Rc<RefCell<Tally>>>,
        /// Byte where the indicator is. It stays there when the pointer leaves.
        pub(super) place: Cell<Option<u64>>,
        /// Where each change that is seen in the bar starts and ends
        pub(super) changes: RefCell<Vec<(u64, u64)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FileMap {
        const NAME: &'static str = "CheckpointsFileMap";
        type Type = super::FileMap;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_accessible_role(gtk::AccessibleRole::Slider);
        }
    }

    impl ObjectImpl for FileMap {}

    impl WidgetImpl for FileMap {
        fn measure(&self, orientation: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            let size = match orientation {
                gtk::Orientation::Vertical => (self.obj().bar_top() + BAR + TICK) as i32 + self.obj().line() + 4,
                _ => 0,
            };
            (size, size, -1, -1)
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let Some(tally) = self.tally.get() else { return };
            let (map, tally) = (self.obj(), tally.borrow());
            if tally.total == 0 {
                return;
            }
            map.draw_bar(snapshot, &tally);
            map.draw_ruler(snapshot, &tally);
            if let Some(place) = self.place.get() {
                map.draw_indicator(snapshot, &tally, place);
            }
        }
    }
}

glib::wrapper! {
    pub struct FileMap(ObjectSubclass<imp::FileMap>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl FileMap {
    pub(crate) fn new(tally: Rc<RefCell<Tally>>) -> Self {
        let map: Self = glib::Object::builder()
            .property("css-classes", ["warning", "caption", "numeric"].map(String::from).to_vec())
            .build();
        let _ = map.imp().tally.set(tally);
        map.update_property(&[
            gtk::accessible::Property::Label(crate::i18n::tr("Changed")),
            gtk::accessible::Property::ValueMin(0.0),
            gtk::accessible::Property::ValueMax(100.0),
        ]);

        let motion = gtk::EventControllerMotion::new();
        motion.connect_enter(glib::clone!(#[weak] map, move |_, x, _| map.point(x)));
        motion.connect_motion(glib::clone!(#[weak] map, move |_, x, _| map.point(x)));
        map.add_controller(motion);

        // On a touch screen, a tap or sliding the finger
        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin(glib::clone!(#[weak] map, move |_, x, _| map.point(x)));
        drag.connect_drag_update(glib::clone!(#[weak] map, move |drag, dx, dy| {
            // Along the bar it is for the indicator; across it, to scroll the page
            if dx.abs() > 8.0 && dx.abs() > dy.abs() {
                drag.set_state(gtk::EventSequenceState::Claimed);
            }
            if let Some((x, _)) = drag.start_point() {
                map.point(x + dx);
            }
        }));
        map.add_controller(drag);
        map
    }

    /// The arrow keys move the indicator. They are for the row of the bar, which has the focus.
    pub(crate) fn keys(&self) -> gtk::EventControllerKey {
        let map = self;
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(#[weak] map, #[upgrade_or] glib::Propagation::Proceed, move |_, key, _, _| {
            let (Some(place), Some(tally)) = (map.imp().place.get(), map.imp().tally.get()) else { return glib::Propagation::Proceed };
            let (total, piece) = (tally.borrow().total, tally.borrow().piece);
            let step = (total / COLUMNS as u64).max(piece);
            // It stops at the edges it goes through
            let edges = || map.imp().changes.borrow().iter().flat_map(|(from, to)| [*from, *to]).collect::<Vec<_>>();
            map.set_place(match key {
                gdk::Key::Left | gdk::Key::KP_Left => {
                    let next = place.saturating_sub(step);
                    edges().into_iter().filter(|edge| (next..place).contains(edge)).max().unwrap_or(next)
                }
                gdk::Key::Right | gdk::Key::KP_Right => {
                    let next = place + step;
                    edges().into_iter().filter(|edge| (place + 1..=next).contains(edge)).min().unwrap_or(next)
                }
                gdk::Key::Home | gdk::Key::KP_Home => 0,
                gdk::Key::End | gdk::Key::KP_End => total,
                _ => return glib::Propagation::Proceed,
            });
            glib::Propagation::Stop
        }));
        keys
    }

    /// Shows the indicator, on the first change. The comparison has finished.
    pub(crate) fn show_indicator(&self) {
        let Some(tally) = self.imp().tally.get() else { return };
        let changes = changes(&tally.borrow());
        let first = changes.first().map(|(from, _)| *from);
        self.imp().changes.replace(changes);
        if let Some(first) = first {
            self.set_place(first);
        }
    }

    pub(crate) fn hide_indicator(&self) {
        self.imp().place.set(None);
        self.queue_draw();
    }

    fn point(&self, x: f64) {
        // Until it has finished, there is no indicator to move
        let (Some(_), Some(tally)) = (self.imp().place.get(), self.imp().tally.get()) else { return };
        let scale = tally.borrow().total as f64 / f64::from(self.width().max(1));
        let place = stick(&self.imp().changes.borrow(), (x * scale).max(0.0) as u64, (REACH * scale) as u64);
        self.set_place(place);
    }

    fn set_place(&self, place: u64) {
        let Some(tally) = self.imp().tally.get() else { return };
        let tally = tally.borrow();
        // Where the piece starts, or the end of the file
        let place = if place >= tally.total { tally.total } else { place / tally.piece * tally.piece };
        self.imp().place.set(Some(place));
        self.update_property(&[
            gtk::accessible::Property::ValueNow(place as f64 * 100.0 / tally.total.max(1) as f64),
            gtk::accessible::Property::ValueText(&exact(place, tally.piece as f64, tally.total)),
        ]);
        self.queue_draw();
    }

    fn text(&self, text: &str) -> pango::Layout {
        self.create_pango_layout(Some(text))
    }

    /// Height of a line of text.
    fn line(&self) -> i32 {
        self.text("0").pixel_size().1
    }

    fn bar_top(&self) -> f32 {
        self.line() as f32 + GAP
    }

    /// Color of the text, and that of the background.
    fn colors(&self) -> (gdk::RGBA, gdk::RGBA) {
        if adw::StyleManager::for_display(&self.display()).is_dark() {
            (gdk::RGBA::new(1.0, 1.0, 1.0, 0.7), gdk::RGBA::new(0.21, 0.21, 0.23, 1.0))
        } else {
            (gdk::RGBA::new(0.0, 0.0, 0.0, 0.65), gdk::RGBA::new(1.0, 1.0, 1.0, 1.0))
        }
    }

    fn draw_bar(&self, snapshot: &gtk::Snapshot, tally: &Tally) {
        let color = self.color();
        let tint = |alpha: f32| gdk::RGBA::new(color.red(), color.green(), color.blue(), alpha);
        let (width, top) = (self.width() as f32, self.bar_top());
        let area = graphene::Rect::new(0.0, top, width, BAR);
        // Half circles at both ends; the changes stay inside too
        snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(area, BAR / 2.0));
        snapshot.append_color(&tint(0.15), &area);
        let step = width / COLUMNS as f32;
        for i in 0..COLUMNS {
            let (from, to) = column(tally, i);
            let share = tally.share(from, to);
            if share > 0.0 {
                // Even a single piece has to be seen
                let left = (i as f32 * step).floor();
                let right = ((i + 1) as f32 * step).ceil();
                snapshot.append_color(&tint(0.4 + 0.6 * share as f32), &graphene::Rect::new(left, top, right - left, BAR));
            }
        }
        snapshot.pop();
    }

    fn draw_ruler(&self, snapshot: &gtk::Snapshot, tally: &Tally) {
        let (width, total, (color, _)) = (self.width() as f32, tally.total as f64, self.colors());
        let faint = color.with_alpha(0.35);
        let top = self.bar_top() + BAR + EXCESS;
        let label = |text: &str, x: f32| {
            let layout = self.text(text);
            let w = layout.pixel_size().0 as f32;
            let left = (x - w / 2.0).clamp(0.0, (width - w).max(0.0));
            (layout, left, left + w)
        };
        let draw = |layout: &pango::Layout, left: f32| {
            snapshot.save();
            snapshot.translate(&graphene::Point::new(left, top + TICK));
            snapshot.append_layout(layout, &color);
            snapshot.restore();
        };
        let mark = |x: f32, height: f32| {
            snapshot.append_color(&faint, &graphene::Rect::new(x.round().min(width - 1.0), top, 1.0, height));
        };
        // The end of the file always has its label; the others, if they fit
        let (end, end_left, _) = label(&rounded(tally.total, total / 100.0, tally.total), width);
        draw(&end, end_left);
        mark(width, TICK);
        let room = (width - end_left) * 1.6;
        let (step, divisions) = nice_step(total * f64::from(room / width));
        // Nothing between two bytes
        let divisions = if step < f64::from(divisions) { 1 } else { divisions };
        let small = step / f64::from(divisions);
        let mut free = 0.0;
        for i in 0..=(total / small) as u32 {
            let place = f64::from(i) * small;
            let x = (place / total * f64::from(width)) as f32;
            let labelled = i % divisions == 0;
            mark(x, if labelled { TICK } else { TICK / 2.0 });
            if labelled {
                let (layout, left, right) = label(&rounded(place as u64, step, tally.total), x);
                if left >= free && right + 8.0 <= end_left {
                    draw(&layout, left);
                    free = right + 8.0;
                }
            }
        }
    }

    fn draw_indicator(&self, snapshot: &gtk::Snapshot, tally: &Tally, place: u64) {
        let (width, top, (color, background)) = (self.width() as f32, self.bar_top(), self.colors());
        let x = ((place as f64 / tally.total as f64) as f32 * width).clamp(2.0, (width - 2.0).max(2.0));
        // With an edge of the color of the background, to be seen on the changes too
        for (half, color) in [(3.0, background), (1.5, color.with_alpha(1.0))] {
            let excess = EXCESS + half - 1.5;
            let area = graphene::Rect::new(x - half, top - excess, 2.0 * half, BAR + 2.0 * excess);
            snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(area, half));
            snapshot.append_color(&color, &area);
            snapshot.pop();
        }
        let changed = self.imp().changes.borrow().iter().any(|(from, to)| (*from..=*to).contains(&place));
        let layout = self.text(&exact(place, tally.piece as f64, tally.total));
        let w = layout.pixel_size().0 as f32;
        snapshot.save();
        snapshot.translate(&graphene::Point::new((x - w / 2.0).clamp(0.0, (width - w).max(0.0)), 0.0));
        snapshot.append_layout(&layout, &if changed { self.color() } else { color });
        snapshot.restore();
    }
}

/// The part of the file in a column of the bar.
fn column(tally: &Tally, i: usize) -> (u64, u64) {
    let place = |i: usize| (tally.total as f64 / COLUMNS as f64 * i as f64) as u64;
    (place(i), place(i + 1))
}

/// Where each change starts and ends, exactly. Those that touch each other in the bar are one.
fn changes(tally: &Tally) -> Vec<(u64, u64)> {
    let mut found: Vec<(u64, u64)> = Vec::new();
    let mut before = false;
    for (from, to) in (0..COLUMNS).map(|i| column(tally, i)) {
        let here = if tally.share(from, to) > 0.0 { tally.changed_within(from, to) } else { None };
        match (here, found.last_mut()) {
            (Some((_, end)), Some(last)) if before => last.1 = end,
            (Some(change), _) => found.push(change),
            _ => {}
        }
        before = here.is_some();
    }
    found
}

/// The nearest edge of a change, if it is at `reach` bytes at most; if not, the same place.
fn stick(changes: &[(u64, u64)], place: u64, reach: u64) -> u64 {
    changes.iter().flat_map(|(from, to)| [*from, *to])
        .min_by_key(|edge| edge.abs_diff(place))
        .filter(|edge| edge.abs_diff(place) <= reach)
        .unwrap_or(place)
}

/// Smallest step of 1, 2 or 5 followed by zeros that reaches `least`, and in how many it is divided.
fn nice_step(least: f64) -> (f64, u32) {
    let power = 10f64.powf(least.max(1.0).log10().floor());
    [(1.0, 5), (2.0, 4), (5.0, 5), (10.0, 5)].into_iter().map(|(n, parts)| (n * power, parts))
        .find(|(step, _)| *step >= least)
        .unwrap_or((10.0 * power, 5))
}

/// Like `exact`, without the zeros at the end.
fn rounded(place: u64, detail: f64, total: u64) -> String {
    let text = exact(place, detail, total);
    let Some(separator) = text.find(['.', ',', '٫']) else { return text };
    let end = text[separator..].char_indices().skip(1).find(|(_, c)| !c.is_numeric()).map_or(text.len(), |(i, _)| separator + i);
    let number = text[..end].trim_end_matches('0');
    let number = if number.len() == separator + text[separator..].chars().next().map_or(0, char::len_utf8) { &text[..separator] } else { number };
    format!("{number}{}", &text[end..])
}

/// A place in a file of `total` bytes, in the unit of its size and with the decimals needed to
/// tell apart places at a distance of `detail` bytes.
fn exact(place: u64, detail: f64, total: u64) -> String {
    let unit = (1..=6).map(|n| 1000u64.pow(n)).take_while(|unit| *unit <= total).last();
    let Some(unit) = unit.filter(|_| place > 0) else {
        return if place == 0 { "0".into() } else { glib::format_size(place).into() };
    };
    let decimals = (unit as f64 / detail.max(1.0)).log10().ceil().max(0.0) as usize;
    let number = format!("{:.decimals$}", place as f64 / unit as f64);
    // Unit and decimal separator, as in the other sizes
    let example = glib::format_size(unit + unit / 2);
    let separator = example.chars().find(|c| !c.is_numeric()).unwrap_or('.');
    let name = example.trim_start_matches(|c: char| c.is_numeric() || c == separator);
    format!("{}{name}", number.replace('.', &separator.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sticks_to_the_edges_of_the_changes() {
        // 1600 bytes, 10 per column: changes in 100..=129 and 805
        let mut bits = [0u8; 200];
        for byte in (100..130).chain([805]) {
            bits[byte / 8] |= 1 << (byte % 8);
        }
        let mut tally = Tally::new();
        tally.add(&[&1600u64.to_le_bytes()[..], &1u64.to_le_bytes(), &[0; 80], &bits].concat()).unwrap();
        assert_eq!(tally.changed_within(0, 1600), Some((100, 806)));
        assert_eq!(tally.changed_within(130, 800), None);
        let changes = changes(&tally);
        assert_eq!(changes, [(100, 130), (805, 806)]);
        let at = |place| stick(&changes, place, 10);
        assert_eq!([95, 104, 126, 139, 800, 812].map(at), [100, 100, 130, 130, 805, 806]);
        assert_eq!([0, 89, 115, 141, 1600].map(at), [0, 89, 115, 141, 1600]);
        // Columns of less than a byte: from the 34th on, it is a single change
        let mut tally = Tally::new();
        tally.add(&[&72u64.to_le_bytes()[..], &1u64.to_le_bytes(), &[0; 80], &[0, 0, 0, 0, 0xfc, 0xff, 0xff, 0xff, 0xff]].concat()).unwrap();
        assert_eq!(super::changes(&tally), [(34, 72)]);
    }

    #[test]
    fn steps_are_round() {
        assert_eq!(nice_step(1.0), (1.0, 5));
        assert_eq!(nice_step(130_000.0), (200_000.0, 4));
        assert_eq!(nice_step(410_000.0), (500_000.0, 5));
        assert_eq!(nice_step(700.0), (1000.0, 5));
    }

    #[test]
    fn positions_share_the_unit_of_the_file() {
        // Spaces and separator depend on the system
        let plain = |s: String| s.replace('\u{a0}', " ").replace(',', ".");
        assert_eq!(plain(rounded(0, 1.0, 5_000_000)), "0");
        assert_eq!(plain(rounded(500_000, 500_000.0, 2_097_152)), "0.5 MB");
        assert_eq!(plain(rounded(2_000_000, 500_000.0, 2_097_152)), "2 MB");
        assert_eq!(plain(rounded(200_000_004_096, 4096.0, 300_000_000_000)), "200.000004 GB");
        assert_eq!(plain(exact(600_000, 10_000.0, 2_097_152)), "0.60 MB");
        assert_eq!(plain(rounded(20_000_000, 1_000_000.0, 52_000_000)), "20 MB");
        assert!(rounded(83, 1.0, 83).starts_with("83"));
    }
}
