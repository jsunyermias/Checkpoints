//! The lists to choose which two versions are compared.

use adw::prelude::*;
use gtk::glib;

use crate::changes;
use crate::snapper::Snapshot;

pub(crate) fn comparison_date(timestamp: i64) -> String {
    glib::DateTime::from_unix_local(timestamp)
        .ok()
        .and_then(|date| date.format("%d/%m/%Y %H:%M").ok())
        .map(|date| date.to_string())
        .unwrap_or_default()
}

pub(crate) fn comparison_label(snapshot: &Snapshot) -> String {
    let name = if snapshot.description.trim().is_empty() {
        snapshot.kind_label().to_owned()
    } else {
        changes::display(&snapshot.description).replace(['\r', '\n'], " ")
    };
    format!("#{} {name}\n{}", snapshot.number, comparison_date(snapshot.date))
}

// Update only the label, without changing the selection or starting another comparison.
pub(crate) fn update_current_time(label: &gtk::Label) {
    let now = glib::real_time();
    label.set_text(&comparison_date(now / 1_000_000));
    let delay = 60_000_000 - now.rem_euclid(60_000_000);
    let weak = label.downgrade();
    glib::timeout_add_local_once(std::time::Duration::from_micros(delay as u64), move || {
        if let Some(label) = weak.upgrade() {
            update_current_time(&label);
        }
    });
}

/// Only the dropdown uses two lines.
pub(crate) fn comparison_factory(in_popup: bool) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_bind(move |_, obj| {
        let Some(item) = obj.downcast_ref::<gtk::ListItem>() else { return };
        let Some(value) = item.item().and_downcast::<gtk::StringObject>() else { return };
        let text = value.string();
        let (name, date) = text.split_once('\n').unwrap_or((&text, ""));
        let title = gtk::Label::builder()
            .label(name)
            .xalign(0.0)
            .single_line_mode(true)
            // In the menu, the name wraps to the available width without widening it.
            .hexpand(in_popup)
            .max_width_chars(if in_popup { 1 } else { 22 })
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        if !in_popup {
            title.set_width_chars(4);
            title.set_tooltip_text(Some(name));
            item.set_child(Some(&title));
            return;
        }
        let row = gtk::Box::new(gtk::Orientation::Vertical, 1);
        row.set_valign(gtk::Align::Center);
        row.set_margin_top(3);
        row.set_margin_bottom(3);
        row.append(&title);
        let timestamp = gtk::Label::builder()
            .label(date)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .xalign(0.0)
            .css_classes(["caption", "dim-label"])
            .build();
        if !text.contains('\n') {
            update_current_time(&timestamp);
        }
        row.append(&timestamp);
        item.set_child(Some(&row));
    });
    factory
}

/// Once the list of a dropdown inside `popover` closes, GTK no longer closes the
/// popover with a click outside, but still keeps the clicks from the window.
/// They reach the popover, as it holds the input.
pub(crate) fn close_on_outside_click(popover: &gtk::Popover) {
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

pub(crate) fn version_selector(label: &str) -> gtk::DropDown {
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

pub(crate) fn ordered_versions(left: u32, right: u32) -> Option<(u32, u32)> {
    if left == right || left == 0 { return None; }
    Some(if right != 0 && right < left { (right, left) } else { (left, right) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comparison_label_keeps_the_local_timestamp_on_its_own_line() {
        let mut snap = Snapshot {
            subvolume: "/".into(),
            number: 42, kind: 1, pre_number: 0, date: 1_700_000_000, user: 0,
            description: "Before\nupdating".into(), cleanup: String::new(),
            userdata: Default::default(),
        };
        let local = glib::DateTime::from_local(2026, 3, 5, 9, 7, 0.0).unwrap();
        snap.date = local.to_unix();
        let date = comparison_date(snap.date);
        assert_eq!(date, "05/03/2026 09:07");
        assert_eq!(comparison_label(&snap), format!("#42 Before updating\n{date}"));
        snap.description.clear();
        assert_eq!(comparison_label(&snap), format!("#42 Pre\n{date}"));
    }

    #[test]
    fn compares_distinct_snapshots_in_time_order() {
        assert_eq!(ordered_versions(12, 0), Some((12, 0)));
        assert_eq!(ordered_versions(12, 13), Some((12, 13)));
        assert_eq!(ordered_versions(13, 12), Some((12, 13)));
        assert_eq!(ordered_versions(12, 12), None);
        assert_eq!(ordered_versions(0, 12), None);
    }
}
