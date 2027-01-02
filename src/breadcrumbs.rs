//! Shared folder buttons for the comparison browsers.
use crate::{changes, i18n::tr};
use adw::prelude::*;
use gtk::glib;

pub(crate) fn scroller(crumbs: &gtk::Box) -> gtk::ScrolledWindow {
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::External)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .hexpand(true)
        .child(crumbs)
        .build();
    // A conventional wheel should work as well as a horizontal touchpad gesture.
    let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
    wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
    let adj = scroll.hadjustment();
    // GTK measures a new trail after the navigation callback returns.
    adj.connect_changed(|adj| adj.set_value(adj.upper()));
    wheel.connect_scroll(move |_, dx, dy| {
        if adj.upper() <= adj.page_size() {
            return glib::Propagation::Proceed;
        }
        let delta = if dx.abs() > dy.abs() { dx } else { dy };
        adj.set_value(adj.value() + delta * 36.0);
        glib::Propagation::Stop
    });
    scroll.add_controller(wheel);
    scroll
}

pub(crate) fn append(crumbs: &gtk::Box, path: &str, navigate: impl Fn(&str) + Clone + 'static) {
    let mut acc = String::new();
    let mut parts = std::iter::once("")
        .chain(path.split('/').filter(|c| !c.is_empty()))
        .peekable();
    while let Some(part) = parts.next() {
        let button = gtk::Button::builder().css_classes(["flat"]).build();
        if part.is_empty() {
            button.set_icon_name("drive-harddisk-symbolic");
            button.set_tooltip_text(Some(tr("Subvolume root")));
        } else {
            acc.push('/');
            acc.push_str(part);
            crumbs.append(
                &gtk::Label::builder()
                    .label("/")
                    .css_classes(["dim-label"])
                    .build(),
            );
            let label = gtk::Label::new(Some(&changes::display(part)));
            if parts.peek().is_none() {
                label.add_css_class("heading");
            }
            button.set_child(Some(&label));
        }
        let target = if acc.is_empty() {
            "/".to_owned()
        } else {
            acc.clone()
        };
        let navigate = navigate.clone();
        button.connect_clicked(move |_| navigate(&target));
        crumbs.append(&button);
    }
}

pub(crate) fn editor() -> (gtk::Entry, gtk::ToggleButton) {
    let address = gtk::Entry::builder()
        .hexpand(true)
        .visible(false)
        .placeholder_text(tr("Path"))
        .secondary_icon_name("go-next-symbolic")
        .build();
    let edit = gtk::ToggleButton::builder()
        .icon_name("document-edit-symbolic")
        .tooltip_text(format!("{} (Ctrl+L)", tr("Path")))
        .css_classes(["flat"])
        .build();
    address.connect_changed(|entry| entry.remove_css_class("error"));
    address.connect_icon_release(|entry, _| entry.emit_activate());
    (address, edit)
}
