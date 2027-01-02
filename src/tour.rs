//! The tour of the first time: the window itself, with example data (see core/src/demo.rs), and what each
//! part is for. It is another process, so that the window that opens afterwards has nothing of it,
//! and it only shows: whatever could be done in the window is out of reach under the explanations.
use super::*;
use crate::i18n::{mark, tr};

/// What only `build` has at hand.
pub(super) struct Places {
    pub cleanup: gtk::Widget,
    pub settings: gtk::Widget,
    pub menu: gtk::Widget,
}

#[derive(Clone, Copy, PartialEq)]
enum Place {
    Nowhere,
    Subvolumes,
    Snapshots,
    New,
    Cleanup,
    Settings,
    Changes,
    Menu,
}

const STEPS: &[(Place, &str, &str)] = &[
    (Place::Nowhere, mark("Welcome"),
        mark("These snapshots are an example: they are not yours and nothing here changes your system.")),
    (Place::Subvolumes, mark("Subvolumes"),
        mark("Each part of the system has its own snapshots. Choose one to see them.")),
    (Place::Snapshots, mark("Snapshots"),
        mark("Each snapshot keeps how everything was at that moment. Click one to see what it contains.")),
    (Place::New, mark("New snapshot"),
        mark("Take one before changing something important. It takes hardly any space.")),
    (Place::Cleanup, mark("Clean up now"),
        mark("Deletes the old snapshots that exceed the limits in the settings. It always asks first.")),
    (Place::Settings, mark("Configuration settings…"),
        mark("How many snapshots are kept, who can use them and whether they are taken automatically.")),
    (Place::Changes, mark("What has changed"),
        mark("The files that were created, modified or deleted. You can restore some of them or the whole snapshot.")),
    (Place::Menu, mark("Main menu"),
        mark("Here you can automate the snapshots, add subvolumes and see this tour again.")),
    (Place::Nowhere, mark("You are ready"), mark("Now you will see your own snapshots.")),
];

const CSS: &str = "
.tour-card {
    background-color: @dialog_bg_color;
    color: @dialog_fg_color;
    border-radius: 15px;
    padding: 18px;
    box-shadow: 0 2px 12px rgba(0, 0, 0, .35);
}
";

/// Space around what is explained, and between it and the explanation.
const MARGIN: f32 = 6.0;
const CARD: i32 = 340;

struct Tour {
    ui: Rc<Ui>,
    places: Places,
    step: Cell<usize>,
    /// What is explained, in the coordinates of `shade`
    hole: Cell<Option<gtk::graphene::Rect>>,
    shade: gtk::DrawingArea,
    card: gtk::Box,
    title: gtk::Label,
    text: gtk::Label,
    count: gtk::Label,
    back: gtk::Button,
    next: gtk::Button,
    skip: gtk::Button,
    /// Offered at the end where there is a system tray
    tray: Option<gtk::CheckButton>,
}

pub(super) fn start(ui: &Rc<Ui>, places: Places) {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(CSS);
    gtk::style_context_add_provider_for_display(&gtk::prelude::WidgetExt::display(&ui.window), &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);

    let title = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["title-3"]).accessible_role(gtk::AccessibleRole::Heading).build();
    let text = gtk::Label::builder().xalign(0.0).wrap(true).max_width_chars(36).build();
    let count = gtk::Label::builder().css_classes(["dim-label", "caption", "numeric"]).hexpand(true).build();
    let skip = gtk::Button::builder().label(tr("Skip")).css_classes(["flat"]).build();
    let back = gtk::Button::builder().label(tr("Back")).build();
    let next = gtk::Button::builder().css_classes(["suggested-action"]).build();
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    for widget in [skip.upcast_ref::<gtk::Widget>(), count.upcast_ref(), back.upcast_ref(), next.upcast_ref()] {
        buttons.append(widget);
    }
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .width_request(CARD)
        .css_classes(["tour-card"])
        .accessible_role(gtk::AccessibleRole::Dialog)
        .build();
    card.append(&title);
    card.append(&text);
    let tray = (crate::tray::offered() && crate::tray::is_installed()).then(|| {
        let check = gtk::CheckButton::builder().label(tr("Show in the system tray")).active(true).visible(false).build();
        card.append(&check);
        check
    });
    card.append(&buttons);

    // Everything of the window is under it, so it gets no clicks. The window can still be moved.
    let shade = gtk::DrawingArea::builder().hexpand(true).vexpand(true).build();
    let handle = gtk::WindowHandle::builder().child(&shade).build();
    ui.window_overlay.add_overlay(&handle);
    ui.window_overlay.add_overlay(&card);
    ui.split.set_can_focus(false);
    ui.split.set_can_target(false);

    let tour = Rc::new(Tour {
        ui: ui.clone(), places, step: Cell::new(0), hole: Cell::new(None),
        shade, card, title, text, count, back, next, skip, tray,
    });
    connect(&tour);
    tour.show(0);
}

fn connect(tour: &Rc<Tour>) {
    let on = |button: &gtk::Button, f: fn(&Tour)| {
        let weak = Rc::downgrade(tour);
        button.connect_clicked(move |_| if let Some(tour) = weak.upgrade() { f(&tour) });
    };
    on(&tour.skip, |tour| tour.ui.window.close());
    on(&tour.back, |tour| tour.show(tour.step.get().saturating_sub(1)));
    on(&tour.next, Tour::advance);

    let weak = Rc::downgrade(tour);
    tour.shade.set_draw_func(move |_, cr, width, height| {
        let Some(tour) = weak.upgrade() else { return };
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.5);
        cr.rectangle(0.0, 0.0, width.into(), height.into());
        if let Some(hole) = tour.hole.get() {
            rounded(cr, &hole);
            cr.set_fill_rule(gtk::cairo::FillRule::EvenOdd);
        }
        let _ = cr.fill();
    });
    // What is explained moves: the pages slide, the list arrives, the window changes its size
    let weak = Rc::downgrade(tour);
    tour.shade.add_tick_callback(move |_, _| {
        let Some(tour) = weak.upgrade() else { return glib::ControlFlow::Break };
        tour.follow();
        glib::ControlFlow::Continue
    });

    // Only the keys of the tour: the shortcuts of the window would do something
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(tour);
    keys.connect_key_pressed(move |_, key, _, mods| {
        use gtk::gdk::{Key, ModifierType};
        let Some(tour) = weak.upgrade() else { return glib::Propagation::Proceed };
        let rtl = tour.card.direction() == gtk::TextDirection::Rtl;
        match key {
            Key::Escape => tour.ui.window.close(),
            Key::w | Key::q if mods.contains(ModifierType::CONTROL_MASK) => tour.ui.window.close(),
            Key::Right if !rtl => tour.advance(),
            Key::Left if rtl => tour.advance(),
            Key::Left | Key::Right => tour.show(tour.step.get().saturating_sub(1)),
            Key::Tab | Key::ISO_Left_Tab | Key::Return | Key::KP_Enter | Key::space => return glib::Propagation::Proceed,
            _ => {}
        }
        glib::Propagation::Stop
    });
    tour.ui.window.add_controller(keys);
    // The tour lives as long as its window
    let kept = RefCell::new(Some(tour.clone()));
    tour.ui.window.connect_destroy(move |_| drop(kept.take()));
}

/// The outline of a rectangle with round corners.
fn rounded(cr: &gtk::cairo::Context, rect: &gtk::graphene::Rect) {
    use std::f64::consts::{FRAC_PI_2, PI};
    let (x, y, w, h) = (f64::from(rect.x()), f64::from(rect.y()), f64::from(rect.width()), f64::from(rect.height()));
    let r = 10f64.min(w / 2.0).min(h / 2.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, PI + FRAC_PI_2);
    cr.close_path();
}

/// Where the explanation goes: beside what it explains, where there is more room.
fn placed(hole: Option<(i32, i32, i32, i32)>, (width, height): (i32, i32), (card_w, card_h): (i32, i32)) -> (i32, i32) {
    let gap = 12;
    let inside = |x: i32, y: i32| (x.min(width - card_w - gap).max(gap), y.min(height - card_h - gap).max(gap));
    let Some((x, y, w, h)) = hole else { return inside((width - card_w) / 2, (height - card_h) / 2) };
    let centre = (x + w / 2 - card_w / 2, y + h / 2 - card_h / 2);
    // How much room is left over there
    let options = [
        (width - x - w - card_w, (x + w + gap, centre.1)),
        (x - card_w, (x - gap - card_w, centre.1)),
        (height - y - h - card_h, (centre.0, y + h + gap)),
        (y - card_h, (centre.0, y - gap - card_h)),
    ];
    match options.into_iter().filter(|(room, _)| *room >= 2 * gap).max_by_key(|(room, _)| *room) {
        Some((_, (x, y))) => inside(x, y),
        // It does not fit beside it: over its lower part
        None => inside(centre.0, height),
    }
}

impl Tour {
    fn advance(&self) {
        if self.step.get() + 1 < STEPS.len() {
            return self.show(self.step.get() + 1);
        }
        if self.tray.as_ref().is_some_and(|check| check.is_active()) {
            if let Err(e) = crate::tray::set_enabled(true) {
                glib::g_warning!("snapper-gtk", "Could not turn on the system tray: {e}");
            }
        }
        self.ui.window.close();
    }

    fn show(&self, step: usize) {
        let (place, title, text) = STEPS[step];
        let last = step + 1 == STEPS.len();
        self.step.set(step);
        self.title.set_label(tr(title).trim_end_matches(['…', '.']));
        self.text.set_label(tr(text));
        self.count.set_label(&format!("{}/{}", step + 1, STEPS.len()));
        self.back.set_visible(step > 0);
        self.skip.set_visible(!last);
        self.next.set_label(if last { tr("Start") } else { tr("Next") });
        if let Some(tray) = &self.tray {
            tray.set_visible(last);
        }
        self.card.update_property(&[gtk::accessible::Property::Label(&self.title.label()), gtk::accessible::Property::Description(tr(text))]);

        let ui = &self.ui;
        if place == Place::Changes {
            if ui.open_snapshot.get().is_none() {
                let (config, number) = crate::demo::PAIR;
                open_from_outside(ui, config.into(), number);
            }
        } else if ui.open_snapshot.get().is_some() {
            ui.close_detail();
        }
        // In a narrow window only one of the two is seen
        ui.split.set_show_content(!matches!(place, Place::Nowhere | Place::Subvolumes | Place::Menu));
        self.next.grab_focus();
    }

    fn widget(&self) -> Option<gtk::Widget> {
        let ui = &self.ui;
        Some(match STEPS[self.step.get()].0 {
            Place::Nowhere => return None,
            Place::Subvolumes => ui.config_list.clone().upcast(),
            Place::Snapshots => ui.snap_list.clone().upcast(),
            Place::New => ui.new_btn.clone().upcast(),
            Place::Cleanup => self.places.cleanup.clone(),
            Place::Settings => self.places.settings.clone(),
            Place::Changes => ui.content_nav.clone().upcast(),
            Place::Menu => self.places.menu.clone(),
        })
    }

    fn follow(&self) {
        let size = (self.shade.width(), self.shade.height());
        let hole = self.widget().filter(|w| w.is_mapped()).and_then(|w| w.compute_bounds(&self.shade)).and_then(|bounds| {
            let all = gtk::graphene::Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
            bounds.inset_r(-MARGIN, -MARGIN).intersection(&all)
        });
        if hole != self.hole.get() {
            self.hole.set(hole);
            self.shade.queue_draw();
        }
        // With its padding, unlike `width` and `height`
        let Some(card) = self.card.compute_bounds(&self.card).map(|r| (r.width() as i32, r.height() as i32)) else { return };
        let (x, y) = placed(hole.map(|r| (r.x() as i32, r.y() as i32, r.width() as i32, r.height() as i32)), size, card);
        // The margin is from the right where that is the start
        let x = if self.card.direction() == gtk::TextDirection::Rtl { size.0 - card.0 - x } else { x };
        if (self.card.margin_start(), self.card.margin_top()) != (x, y) {
            self.card.set_halign(gtk::Align::Start);
            self.card.set_valign(gtk::Align::Start);
            self.card.set_margin_start(x);
            self.card.set_margin_top(y);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::placed;

    #[test]
    fn the_explanation_is_beside_what_it_explains() {
        let (window, card) = ((960, 640), (340, 200));
        assert_eq!(placed(None, window, card), (310, 220));
        let overlaps = |hole: (i32, i32, i32, i32)| {
            let (x, y) = placed(Some(hole), window, card);
            assert!(x >= 0 && y >= 0 && x + card.0 <= window.0 && y + card.1 <= window.1, "{hole:?}: {x},{y}");
            x < hole.0 + hole.2 && hole.0 < x + card.0 && y < hole.1 + hole.3 && hole.1 < y + card.1
        };
        assert!(!overlaps((0, 40, 280, 200)));
        assert!(!overlaps((900, 4, 40, 40)));
        assert!(!overlaps((300, 90, 640, 300)));
        assert!(overlaps((0, 0, 960, 640)));
        // Narrower than it should be: it still is inside
        assert_eq!(placed(Some((0, 0, 360, 294)), (360, 294), card), (12, 82));
    }
}
