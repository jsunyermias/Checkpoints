//! What the file explorers and the snapshot list share to select things:
//! the round buttons and the floating counter in the bottom-left corner.
use adw::prelude::*;

/// The button takes the width of a header button (34 px), so a column of circles
/// lines up with the buttons above it, and its whole area can be clicked.
pub const CSS: &str = "
checkbutton.selection-circle { padding: 7px; min-width: 20px; min-height: 20px; }
checkbutton.selection-circle check {
    min-width: 14px;
    min-height: 14px;
    padding: 3px;
    margin: 0;
    -gtk-icon-size: 14px;
}
.explorer-list > row { min-height: 34px; }
.explorer-list > row:dir(ltr) { padding: 0 8px 0 0; }
.explorer-list > row:dir(rtl) { padding: 0 0 0 8px; }
label.boot-mark {
    padding: 2px 8px;
    border-radius: 9px;
    background-color: alpha(@accent_bg_color, .15);
    color: @accent_color;
}
row.search-match { background-image: linear-gradient(alpha(@warning_bg_color, .25), alpha(@warning_bg_color, .25)); }
row.search-current { background-image: linear-gradient(alpha(@warning_bg_color, .65), alpha(@warning_bg_color, .65)); }
label.selection-count {
    padding: 6px 12px;
    border-radius: 12px;
    background-color: @popover_bg_color;
    color: @popover_fg_color;
    box-shadow: 0 1px 3px rgba(0,0,0,.25), 0 0 0 1px rgba(0,0,0,.06);
}
";

pub fn circle(label: &str) -> gtk::CheckButton {
    let circle = gtk::CheckButton::builder()
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .css_classes(["selection-mode", "selection-circle"])
        .build();
    circle.update_property(&[gtk::accessible::Property::Label(label)]);
    circle
}

/// Hidden while nothing is selected. It does not take clicks from what is below.
pub fn counter() -> gtk::Label {
    gtk::Label::builder()
        .halign(gtk::Align::Start)
        .valign(gtk::Align::End)
        .margin_start(8)
        .margin_end(8)
        .margin_bottom(8)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["selection-count"])
        .can_target(false)
        .visible(false)
        .build()
}

/// State of the circle that selects everything: (active, inconsistent, sensitive).
/// `here`: selected among the `selectable` items shown; `total`: also elsewhere.
pub fn all_state(here: usize, selectable: usize, total: usize) -> (bool, bool, bool) {
    let all = selectable > 0 && here == selectable;
    (all, !all && total > 0, selectable > 0 || total > 0)
}

pub fn show_all_state(circle: &gtk::CheckButton, (active, inconsistent, sensitive): (bool, bool, bool)) {
    use crate::i18n::tr;
    circle.set_active(active);
    circle.set_inconsistent(inconsistent);
    circle.set_sensitive(sensitive);
    circle.set_tooltip_text(Some(if active { tr("Deselect all") } else { tr("Select all") }));
}

#[cfg(test)]
mod tests {
    use super::all_state;

    #[test]
    fn select_all_circle() {
        assert_eq!(all_state(0, 0, 0), (false, false, false));
        assert_eq!(all_state(0, 3, 0), (false, false, true));
        assert_eq!(all_state(1, 3, 1), (false, true, true));
        assert_eq!(all_state(3, 3, 3), (true, false, true));
        // Selected in another folder: it can still be cleared from here
        assert_eq!(all_state(0, 0, 2), (false, true, true));
    }
}
