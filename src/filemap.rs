//! The bar that shows where a file changed, with a ruler of positions below it and a magnifier
//! that follows the pointer.
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk, pango};

use crate::content::{Tally, BLOCK};

/// Pieces of the bar.
const PARTS: usize = 160;
const BAR: f32 = 14.0;
/// Room above the bar for the magnifier, and between the bar and the ruler
const ABOVE: f32 = 6.0;
const TICK: f32 = 4.0;
const LENS_WIDTH: f32 = 180.0;
const LENS_BAR: f32 = 20.0;
/// Magnification to start with
const ZOOM: f64 = 8.0;
/// Width of a block at the highest magnification
const BLOCK_WIDTH: f64 = 24.0;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct FileMap {
        pub(super) tally: OnceCell<Rc<RefCell<Tally>>>,
        /// Where the magnifier is, if it is shown
        pub(super) pointer: Cell<Option<f64>>,
        pub(super) zoom: Cell<f64>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FileMap {
        const NAME: &'static str = "CheckpointsFileMap";
        type Type = super::FileMap;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_accessible_role(gtk::AccessibleRole::Img);
        }
    }

    impl ObjectImpl for FileMap {}

    impl WidgetImpl for FileMap {
        fn measure(&self, orientation: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            let size = match orientation {
                gtk::Orientation::Vertical => (ABOVE + BAR + TICK) as i32 + self.obj().text("0").pixel_size().1 + 4,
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
            if let Some(x) = self.pointer.get() {
                map.draw_lens(snapshot, &tally, x);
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
        let map: Self = glib::Object::builder().property("css-classes", ["warning", "caption", "numeric"].map(String::from).to_vec()).build();
        let _ = map.imp().tally.set(tally);
        map.imp().zoom.set(ZOOM);
        map.update_property(&[gtk::accessible::Property::Label(crate::i18n::tr("Changed"))]);

        let motion = gtk::EventControllerMotion::new();
        motion.connect_enter(glib::clone!(#[weak] map, move |_, x, _| map.point(Some(x))));
        motion.connect_motion(glib::clone!(#[weak] map, move |_, x, _| map.point(Some(x))));
        motion.connect_leave(glib::clone!(#[weak] map, move |_| map.point(None)));
        map.add_controller(motion);

        // On a touch screen there is no pointer: the finger moves the magnifier
        let drag = gtk::GestureDrag::builder().touch_only(true).build();
        drag.connect_drag_begin(glib::clone!(#[weak] map, move |_, x, _| map.point(Some(x))));
        drag.connect_drag_update(glib::clone!(#[weak] map, move |drag, dx, _| {
            if let Some((x, _)) = drag.start_point() {
                map.point(Some(x + dx));
            }
        }));
        drag.connect_end(glib::clone!(#[weak] map, move |_, _| map.point(None)));
        map.add_controller(drag);

        let pinch = gtk::GestureZoom::new();
        let before = Rc::new(Cell::new(ZOOM));
        pinch.connect_begin(glib::clone!(#[weak] map, #[strong] before, move |_, _| before.set(map.zoom())));
        pinch.connect_scale_changed(glib::clone!(#[weak] map, move |pinch, scale| {
            map.set_zoom(before.get() * scale);
            if let Some((x, _)) = pinch.bounding_box_center() {
                map.point(Some(x));
            }
        }));
        map.add_controller(pinch);

        // Without Ctrl the wheel goes on scrolling the page
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        wheel.connect_scroll(glib::clone!(#[weak] map, #[upgrade_or] glib::Propagation::Proceed, move |wheel, _, dy| {
            if !wheel.current_event_state().contains(gdk::ModifierType::CONTROL_MASK) {
                return glib::Propagation::Proceed;
            }
            map.set_zoom(map.zoom() * 1.25f64.powf(-dy));
            glib::Propagation::Stop
        }));
        map.add_controller(wheel);
        map
    }

    fn point(&self, x: Option<f64>) {
        self.imp().pointer.set(x.map(|x| x.clamp(0.0, f64::from(self.width()))));
        self.queue_draw();
    }

    /// The highest magnification: beyond it there is nothing more to see.
    fn highest(&self) -> f64 {
        let total = self.imp().tally.get().map_or(0, |t| t.borrow().total);
        total as f64 / BLOCK as f64 * BLOCK_WIDTH / f64::from(self.width().max(1))
    }

    fn zoom(&self) -> f64 {
        self.imp().zoom.get().min(self.highest())
    }

    fn set_zoom(&self, zoom: f64) {
        self.imp().zoom.set(zoom.clamp(2.0, self.highest().max(2.0)));
        self.queue_draw();
    }

    fn text(&self, text: &str) -> pango::Layout {
        self.create_pango_layout(Some(text))
    }

    /// Text color, and background of the magnifier.
    fn colors(&self) -> (gdk::RGBA, gdk::RGBA) {
        if adw::StyleManager::for_display(&self.display()).is_dark() {
            (gdk::RGBA::new(1.0, 1.0, 1.0, 0.7), gdk::RGBA::new(0.21, 0.21, 0.23, 1.0))
        } else {
            (gdk::RGBA::new(0.0, 0.0, 0.0, 0.65), gdk::RGBA::new(1.0, 1.0, 1.0, 1.0))
        }
    }

    /// The changes from byte `from` on, `scale` bytes per pixel, in columns of width `step`.
    fn draw_changes(&self, snapshot: &gtk::Snapshot, tally: &Tally, area: &graphene::Rect, from: f64, scale: f64, step: f32) {
        let color = self.color();
        let tint = |alpha: f32| gdk::RGBA::new(color.red(), color.green(), color.blue(), alpha);
        // Half circles at both ends; the changes stay inside too
        snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(*area, area.height() / 2.0));
        snapshot.append_color(&tint(0.15), area);
        let mut x = 0.0f32;
        while x < area.width() {
            let place = |x: f32| (from + f64::from(x) * scale) as u64;
            let share = tally.share(place(x), place(x + step));
            if share > 0.0 {
                // Even a single block has to be seen
                let left = x.floor();
                snapshot.append_color(&tint(0.4 + 0.6 * share as f32), &graphene::Rect::new(area.x() + left, area.y(), (x + step).ceil() - left, area.height()));
            }
            x += step;
        }
        snapshot.pop();
    }

    fn draw_bar(&self, snapshot: &gtk::Snapshot, tally: &Tally) {
        let width = self.width() as f32;
        let area = graphene::Rect::new(0.0, ABOVE, width, BAR);
        self.draw_changes(snapshot, tally, &area, 0.0, tally.total as f64 / f64::from(width), width / PARTS as f32);
    }

    fn draw_ruler(&self, snapshot: &gtk::Snapshot, tally: &Tally) {
        let (width, total, (color, _)) = (self.width() as f32, tally.total as f64, self.colors());
        let faint = color.with_alpha(0.35);
        let top = ABOVE + BAR + 2.0;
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
        let (end, end_left, _) = label(&position(tally.total, total / 100.0, tally.total), width);
        draw(&end, end_left);
        mark(width, TICK);
        let room = (width - end_left) * 1.6;
        let (step, divisions) = nice_step(total * f64::from(room / width));
        let small = step / f64::from(divisions);
        let mut free = 0.0;
        for i in 0..=(total / small) as u32 {
            let place = f64::from(i) * small;
            let x = (place / total * f64::from(width)) as f32;
            let labelled = i % divisions == 0;
            mark(x, if labelled { TICK } else { TICK / 2.0 });
            if labelled {
                let (layout, left, right) = label(&position(place as u64, step, tally.total), x);
                if left >= free && right + 8.0 <= end_left {
                    draw(&layout, left);
                    free = right + 8.0;
                }
            }
        }
    }

    fn draw_lens(&self, snapshot: &gtk::Snapshot, tally: &Tally, x: f64) {
        let (width, height, zoom) = (self.width() as f32, self.height() as f32, self.zoom());
        // Everything can already be seen in the bar
        if zoom < 1.5 {
            return;
        }
        let lens = LENS_WIDTH.min(width);
        let left = (x as f32 - lens / 2.0).clamp(0.0, width - lens);
        // What is under the pointer stays under it
        let scale = tally.total as f64 / f64::from(width) / zoom;
        let inner = lens - 12.0;
        // Some pixels before the ends, so as to reach them easily
        let place = ((x - 4.0) / f64::from(width - 8.0).max(1.0)).clamp(0.0, 1.0) * tally.total as f64;
        let inside = (x - f64::from(left + 6.0)).clamp(0.0, f64::from(inner));
        let span = f64::from(inner) * scale;
        let from = (place - inside * scale).clamp(0.0, (tally.total as f64 - span).max(0.0));
        let (color, background) = self.colors();
        let frame = gsk::RoundedRect::from_rect(graphene::Rect::new(left, 0.0, lens, height), 9.0);
        snapshot.append_outset_shadow(&frame, &gdk::RGBA::new(0.0, 0.0, 0.0, 0.35), 0.0, 1.0, 0.0, 4.0);
        snapshot.push_rounded_clip(&frame);
        snapshot.append_color(&background, frame.bounds());
        snapshot.pop();
        snapshot.append_border(&frame, &[1.0; 4], &[color.with_alpha(0.2); 4]);
        let area = graphene::Rect::new(left + 6.0, 4.0, inner, LENS_BAR);
        self.draw_changes(snapshot, tally, &area, from, scale, 1.0);

        let to = ((from + span) as u64).min(tally.total);
        let text = self.text(&format!("{} – {}", exact(from as u64, span / 10.0, tally.total), exact(to, span / 10.0, tally.total)));
        let (w, h) = text.pixel_size();
        snapshot.save();
        snapshot.translate(&graphene::Point::new(left + (lens - w as f32) / 2.0, (height + 4.0 + LENS_BAR - h as f32) / 2.0));
        snapshot.append_layout(&text, &color.with_alpha(0.9));
        snapshot.restore();
    }
}

/// Smallest step of 1, 2 or 5 followed by zeros that reaches `least`, and in how many it is divided.
fn nice_step(least: f64) -> (f64, u32) {
    let power = 10f64.powf(least.max(1.0).log10().floor());
    [(1.0, 5), (2.0, 4), (5.0, 5), (10.0, 5)].into_iter().map(|(n, parts)| (n * power, parts))
        .find(|(step, _)| *step >= least)
        .unwrap_or((10.0 * power, 5))
}

/// Like `exact`, without the zeros at the end.
fn position(place: u64, detail: f64, total: u64) -> String {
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
        assert_eq!(plain(position(0, 1.0, 5_000_000)), "0");
        assert_eq!(plain(position(500_000, 500_000.0, 2_097_152)), "0.5 MB");
        assert_eq!(plain(position(2_000_000, 500_000.0, 2_097_152)), "2 MB");
        assert_eq!(plain(position(200_000_004_096, 4096.0, 300_000_000_000)), "200.000004 GB");
        assert_eq!(plain(exact(600_000, 10_000.0, 2_097_152)), "0.60 MB");
        assert_eq!(plain(position(20_000_000, 1_000_000.0, 52_000_000)), "20 MB");
        assert!(position(83, 1.0, 83).starts_with("83"));
    }
}
