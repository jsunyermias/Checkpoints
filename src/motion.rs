//! How things appear and disappear. All of it follows the setting of the system that turns
//! animations off: then each thing is directly at its end.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

/// As long as the ones of GTK's stacks.
const TIME: u32 = 200;
/// What is read in less than this does not show that it is loading.
const LATE: f64 = 250.0;

fn opacity(widget: &gtk::Widget) -> adw::TimedAnimation {
    let target = adw::PropertyAnimationTarget::new(widget, "opacity");
    adw::TimedAnimation::builder().widget(widget).duration(TIME).easing(adw::Easing::EaseOutCubic).target(&target).build()
}

/// A widget over the others that fades in and out instead of jumping.
#[derive(Clone)]
pub(crate) struct Fading<W> {
    widget: W,
    shown: Rc<Cell<bool>>,
    animation: adw::TimedAnimation,
}

impl<W> std::ops::Deref for Fading<W> {
    type Target = W;

    fn deref(&self) -> &W {
        &self.widget
    }
}

impl<W: IsA<gtk::Widget>> Fading<W> {
    /// It begins hidden.
    pub(crate) fn new(widget: W) -> Self {
        widget.set_visible(false);
        widget.set_opacity(0.0);
        let shown = Rc::new(Cell::new(false));
        let animation = opacity(widget.upcast_ref());
        let (weak, now) = (widget.downgrade(), shown.clone());
        animation.connect_done(move |_| {
            if let Some(widget) = weak.upgrade().filter(|_| !now.get()) {
                widget.set_visible(false);
            }
        });
        Self { widget, shown, animation }
    }

    pub(crate) fn reveal(&self, shown: bool) {
        if self.shown.replace(shown) == shown {
            return;
        }
        if shown {
            self.widget.set_visible(true);
        }
        // From where it was, if it had not finished
        self.animation.set_value_from(self.widget.opacity());
        self.animation.set_value_to(if shown { 1.0 } else { 0.0 });
        self.animation.play();
    }
}

/// Something new fades in, once it is on the screen.
pub(crate) fn appear(widget: &impl IsA<gtk::Widget>) {
    let widget = widget.upcast_ref::<gtk::Widget>();
    widget.set_opacity(0.0);
    let animation = opacity(widget);
    animation.set_value_to(1.0);
    if widget.is_mapped() {
        return animation.play();
    }
    let handler = Rc::new(Cell::new(None));
    let id = widget.connect_map(glib::clone!(#[strong] handler, move |widget| {
        animation.play();
        if let Some(id) = handler.take() {
            widget.disconnect(id);
        }
    }));
    handler.set(Some(id));
}

/// Each time that it is shown, only if what it waits for takes a while.
pub(crate) fn show_late(widget: &impl IsA<gtk::Widget>) {
    let target = adw::CallbackAnimationTarget::new(glib::clone!(#[weak(rename_to = widget)] widget.as_ref(), move |time| {
        widget.set_opacity(((time - LATE) / f64::from(TIME)).clamp(0.0, 1.0));
    }));
    let end = LATE as u32 + TIME;
    let animation = adw::TimedAnimation::builder()
        .widget(widget).value_to(f64::from(end)).duration(end).easing(adw::Easing::Linear).target(&target).build();
    widget.connect_map(move |_| {
        animation.reset();
        animation.play();
    });
}

/// How much is left of what follows something, `seconds` later: the same whatever the screen's rate.
pub(crate) fn left(seconds: f64) -> f64 {
    (-seconds / 0.07).exp()
}

/// Whether the user wants animations.
pub(crate) fn is_on(widget: &impl IsA<gtk::Widget>) -> bool {
    adw::is_animations_enabled(widget)
}

#[cfg(test)]
mod tests {
    #[test]
    fn follows_at_any_rate() {
        let (slow, quick) = (super::left(0.1), (0..10).map(|_| super::left(0.01)).product::<f64>());
        assert!((slow - quick).abs() < 1e-9 && slow < 0.25);
        assert_eq!(super::left(0.0), 1.0);
    }
}
