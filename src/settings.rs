//! Dialogs: configuration settings, automatic routines,
//! new configuration and snapshot editing.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::edit::{is_important, save_edit, SnapshotEdit};
use crate::snapper::{self, Snapshot};
use crate::systemd::{self, controls_usable, status_text, Systemd, TimerStatus};
use crate::values::{access_changes, can_create, clean_path, config_name, snapshots_path, valid_limit, valid_size};
use crate::window::{self, Ui};

type Pending = Rc<RefCell<HashMap<String, String>>>;

// ── Fields of /etc/snapper/configs/<config> ──────────────────────────

#[derive(Clone, Copy)]
enum Kind {
    Bool,
    /// Number or “min-max” range
    Limit,
    /// Seconds, shown in minutes
    Minutes,
    /// Fraction 0–1, shown as %
    Percent,
    Text,
    /// One of these values; the first is the one snapper uses if it is not set
    Choice(&'static [(&'static str, &'static str)]),
}

struct Field {
    key: &'static str,
    title: &'static str,
    subtitle: &'static str,
    kind: Kind,
}

const fn f(key: &'static str, title: &'static str, subtitle: &'static str, kind: Kind) -> Field {
    Field { key, title, subtitle, kind }
}

const GROUPS: &[(&str, &str, &[Field])] = &[
    (
        crate::i18n::mark("Timeline snapshots"),
        crate::i18n::mark("Created by the “Timeline snapshots” routine. How many of each type to keep:"),
        &[
            f("TIMELINE_CREATE", crate::i18n::mark("Create timeline snapshots"), "", Kind::Bool),
            f("TIMELINE_CLEANUP", crate::i18n::mark("Clean up old snapshots"), crate::i18n::mark("According to the limits below"), Kind::Bool),
            f("TIMELINE_LIMIT_HOURLY", crate::i18n::mark("Hourly"), "", Kind::Limit),
            f("TIMELINE_LIMIT_DAILY", crate::i18n::mark("Daily"), "", Kind::Limit),
            f("TIMELINE_LIMIT_WEEKLY", crate::i18n::mark("Weekly"), "", Kind::Limit),
            f("TIMELINE_LIMIT_MONTHLY", crate::i18n::mark("Monthly"), "", Kind::Limit),
            f("TIMELINE_LIMIT_QUARTERLY", crate::i18n::mark("Quarterly"), "", Kind::Limit),
            f("TIMELINE_LIMIT_YEARLY", crate::i18n::mark("Yearly"), "", Kind::Limit),
            f("TIMELINE_MIN_AGE", crate::i18n::mark("Minimum age for deletion"), crate::i18n::mark("Minutes"), Kind::Minutes),
        ],
    ),
    (
        crate::i18n::mark("Number cleanup"),
        crate::i18n::mark("For snapshots with “number” cleanup, such as package installation snapshots"),
        &[
            f("NUMBER_CLEANUP", crate::i18n::mark("Clean up by number"), "", Kind::Bool),
            f("NUMBER_LIMIT", crate::i18n::mark("Maximum"), "", Kind::Limit),
            f("NUMBER_LIMIT_IMPORTANT", crate::i18n::mark("Maximum important"), "", Kind::Limit),
            f("NUMBER_MIN_AGE", crate::i18n::mark("Minimum age for deletion"), crate::i18n::mark("Minutes"), Kind::Minutes),
        ],
    ),
    (
        crate::i18n::mark("Empty pre/post pairs"),
        "",
        &[
            f("EMPTY_PRE_POST_CLEANUP", crate::i18n::mark("Delete unchanged pairs"), "", Kind::Bool),
            f("EMPTY_PRE_POST_MIN_AGE", crate::i18n::mark("Minimum age for deletion"), crate::i18n::mark("Minutes"), Kind::Minutes),
        ],
    ),
    (
        crate::i18n::mark("Space"),
        crate::i18n::mark("Requires Btrfs quotas (QGROUP). Applies during cleanup."),
        &[
            f("SPACE_LIMIT", crate::i18n::mark("Maximum snapshot usage"), crate::i18n::mark("% of the filesystem"), Kind::Percent),
            f("FREE_LIMIT", crate::i18n::mark("Minimum free space"), crate::i18n::mark("% of the filesystem"), Kind::Percent),
        ],
    ),
    (
        crate::i18n::mark("Access"),
        crate::i18n::mark("Users and groups that can use this configuration without being root"),
        &[
            f("ALLOW_USERS", crate::i18n::mark("Users"), "", Kind::Text),
            f("ALLOW_GROUPS", crate::i18n::mark("Groups"), "", Kind::Text),
            f("SYNC_ACL", crate::i18n::mark("Grant access to the .snapshots folder"), crate::i18n::mark("Required to explore and view differences"), Kind::Bool),
        ],
    ),
    (
        crate::i18n::mark("Advanced"),
        "",
        &[f(
            "BACKGROUND_COMPARISON",
            crate::i18n::mark("Compare in the background"),
            crate::i18n::mark("After creating pre/post pairs"),
            Kind::Bool,
        ),
        // Not zstd: no version of snapper supports it yet, and it would leave them uncompressed
        f(
            "COMPRESSION",
            crate::i18n::mark("Compress the change lists"),
            "",
            Kind::Choice(&[("gzip", "gzip"), ("none", "none")]),
        )],
    ),
];

fn spin_row(field: &Field, min: f64, max: f64, digits: u32, value: f64) -> adw::SpinRow {
    let row = adw::SpinRow::with_range(min, max, 1.0);
    row.set_title(crate::i18n::tr(field.title));
    if !crate::i18n::tr(field.subtitle).is_empty() {
        row.set_subtitle(crate::i18n::tr(field.subtitle));
    }
    row.set_digits(digits);
    row.set_value(value);
    row
}

/// Fields with an invalid value on screen (they are not saved and a warning is shown).
type Invalid = Rc<RefCell<std::collections::BTreeSet<&'static str>>>;

fn field_row(field: &Field, value: &str, pending: &Pending, invalid: &Invalid) -> gtk::Widget {
    let key = field.key.to_string();
    let p = pending.clone();
    let set = move |v: String| {
        p.borrow_mut().insert(key.clone(), v);
    };
    // An invalid value does not leave the last valid one pending: it is discarded and a warning is shown
    let (p, inv, fkey) = (pending.clone(), invalid.clone(), field.key);
    let mark_invalid = move |bad: bool| {
        if bad {
            p.borrow_mut().remove(fkey);
            inv.borrow_mut().insert(fkey);
        } else {
            inv.borrow_mut().remove(fkey);
        }
    };

    match field.kind {
        Kind::Bool => {
            let row = adw::SwitchRow::builder()
                .title(crate::i18n::tr(field.title))
                .active(value == "yes")
                .build();
            if !crate::i18n::tr(field.subtitle).is_empty() {
                row.set_subtitle(crate::i18n::tr(field.subtitle));
            }
            row.connect_active_notify(move |r| set(if r.is_active() { "yes" } else { "no" }.into()));
            row.upcast()
        }
        Kind::Choice(options) => {
            // Another value, set by hand, is kept as one more option
            let mut values: Vec<String> = options.iter().map(|o| o.0.to_owned()).collect();
            let mut labels: Vec<String> = options.iter().map(|o| crate::i18n::tr(o.1).to_owned()).collect();
            if !value.is_empty() && !values.iter().any(|v| v == value) {
                values.push(value.to_owned());
                labels.push(value.to_owned());
            }
            let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
            let row = adw::ComboRow::builder()
                .title(crate::i18n::tr(field.title))
                .subtitle(crate::i18n::tr(field.subtitle))
                .model(&gtk::StringList::new(&labels))
                .selected(values.iter().position(|v| v == value).unwrap_or(0) as u32)
                .build();
            row.connect_selected_notify(move |r| {
                if let Some(v) = values.get(r.selected() as usize) { set(v.clone()) }
            });
            row.upcast()
        }
        Kind::Minutes => {
            let secs: f64 = value.parse().unwrap_or(0.0);
            let row = spin_row(field, 0.0, 525_600.0, 0, (secs / 60.0).round());
            row.connect_value_notify(move |r| set(format!("{}", (r.value() * 60.0) as u64)));
            row.upcast()
        }
        // Fraction (0.5): edited as %. If the configuration has an absolute
        // size (snapper accepts that too), it is edited as is, as text.
        Kind::Percent if value.trim().parse::<f64>().is_ok_and(|f| (0.0..=1.0).contains(&f)) => {
            let frac: f64 = value.trim().parse().unwrap_or(0.0);
            let row = spin_row(field, 0.0, 100.0, 0, (frac * 100.0).round());
            row.connect_value_notify(move |r| set(format!("{:.2}", r.value() / 100.0)));
            row.upcast()
        }
        // Limits always as text: they accept a number or a range (“2-10”)
        Kind::Limit | Kind::Text | Kind::Percent => {
            let is_limit = matches!(field.kind, Kind::Limit);
            let is_size = matches!(field.kind, Kind::Percent);
            let title = if is_limit {
                crate::trf!("{arg0} (number or “min-max” range)", arg0 = crate::i18n::tr(field.title))
            } else if is_size {
                crate::trf!("{arg0} (fraction or size)", arg0 = crate::i18n::tr(field.title))
            } else {
                crate::i18n::tr(field.title).to_string()
            };
            let row = adw::EntryRow::builder().title(title).text(value).build();
            row.connect_changed(move |r| {
                let text = r.text().trim().to_string();
                let bad = (is_limit && !valid_limit(&text)) || (is_size && !valid_size(&text));
                mark_invalid(bad);
                if bad {
                    r.add_css_class("error");
                } else {
                    r.remove_css_class("error");
                    set(text);
                }
            });
            row.upcast()
        }
    }
}

fn info_row(title: &str, value: &str) -> adw::ActionRow {
    adw::ActionRow::builder()
        .title(title)
        .subtitle(value)
        .use_markup(false)
        .css_classes(["property"])
        .build()
}

/// Sets up Btrfs quotas for `cfg` through snapperd, as `snapper setup-quota` does.
fn quota_row(ui: &Rc<Ui>, cfg: &str, subvolume: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(crate::i18n::tr("Btrfs quotas"))
        .subtitle(crate::i18n::tr("Not set up: the space limits are not applied and the space each snapshot uses is unknown"))
        .build();
    let button = gtk::Button::builder()
        .label(crate::i18n::tr("Set up"))
        .valign(gtk::Align::Center)
        .build();
    row.add_suffix(&button);
    let (ui, cfg, subvolume, weak_row) = (ui.clone(), cfg.to_string(), subvolume.to_string(), row.downgrade());
    button.connect_clicked(move |button| {
        let (ui, cfg, subvolume, weak_row, button) = (ui.clone(), cfg.clone(), subvolume.clone(), weak_row.clone(), button.clone());
        glib::spawn_future_local(async move {
            let Some(_lock) = window::lock_config(&ui, &cfg) else { return };
            button.set_sensitive(false);
            match snapper::setup_quota(&cfg, &subvolume).await {
                Ok(()) => {
                    // Nothing left to do here
                    if let Some(row) = weak_row.upgrade() {
                        row.set_visible(false);
                    }
                    ui.toast(crate::i18n::tr("Btrfs quotas set up"));
                    // The list can now show the space each snapshot uses
                    window::load_configs(&ui, ui.current_config());
                }
                Err(e) => {
                    button.set_sensitive(true);
                    ui.toast(&e);
                }
            }
        });
    });
    row
}

/// Asks and deletes `cfg` with all its snapshots. `None` if it was not started.
pub async fn confirm_delete_config(ui: &Rc<Ui>, parent: &impl IsA<gtk::Widget>, cfg: &str) -> Option<Result<(), String>> {
    let proxy = ui.proxy()?;
    let subvolume = ui.configs.borrow().iter().find(|c| c.name == cfg)?.subvolume.clone();
    let mut what = subvolume.clone();
    if let Ok(list) = proxy.list_snapshots(cfg).await {
        let n = list.iter().filter(|s| s.number != 0).count();
        what = format!("{what} · {}", crate::trnf!("{n} snapshot", "{n} snapshots", n, n = n));
    }
    let confirm = adw::AlertDialog::new(
        Some(&crate::trf!("Delete “{cfg}”?", cfg = cfg)),
        Some(&format!("{what}\n\n{}", crate::i18n::tr("The configuration and all its snapshots will be deleted. This cannot be undone."))),
    );
    confirm.add_responses(&[("cancel", crate::i18n::tr("_Cancel")), ("delete", crate::i18n::tr("_Delete"))]);
    confirm.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    confirm.set_default_response(Some("cancel"));
    confirm.set_close_response("cancel");
    if confirm.choose_future(Some(parent)).await != "delete" {
        return None;
    }
    // Not while another operation is running on that configuration
    let lock = window::lock_config(ui, cfg)?;
    let res = snapper::delete_config(cfg, &subvolume).await;
    drop(lock);
    if res.is_ok() {
        ui.toast(&crate::trf!("Configuration “{cfg}” deleted", cfg = cfg));
    }
    // Also after an error: Snapper deletes the snapshots first
    window::load_configs(ui, None);
    Some(res)
}

/// Settings of the selected configuration.
pub fn config_dialog(ui: &Rc<Ui>) {
    let (Some(proxy), Some(cfg)) = (ui.proxy(), ui.current_config()) else { return };
    let ui = ui.clone();

    glib::spawn_future_local(async move {
        let config = match snapper::get_config(&proxy, &cfg).await {
            Ok(c) => c,
            Err(e) => return ui.toast(crate::privileged::display_error(&e)),
        };
        let pending: Pending = Rc::default();
        let invalid: Invalid = Rc::default();

        let dialog = adw::PreferencesDialog::builder()
            .title(crate::trf!("Settings for “{cfg}”", cfg = cfg))
            .search_enabled(false)
            .build();
        let page = adw::PreferencesPage::new();

        let info = adw::PreferencesGroup::builder().title(crate::i18n::tr("Configuration")).build();
        info.add(&info_row(crate::i18n::tr("Subvolume"), &config.subvolume));
        for (key, title) in [("FSTYPE", crate::i18n::tr("Filesystem")), ("QGROUP", crate::i18n::tr("Quota group"))] {
            if let Some(v) = config.attrs.get(key).filter(|v| !v.is_empty()) {
                info.add(&info_row(title, v));
            }
        }
        page.add(&info);
        // Space limits use Btrfs quotas: they do nothing on LVM
        let btrfs = config.attrs.get("FSTYPE").is_none_or(|f| f == "btrfs");

        for (title, description, fields) in GROUPS {
            if !btrfs && fields.iter().any(|f| f.key == "SPACE_LIMIT") {
                continue;
            }
            let group = adw::PreferencesGroup::builder().title(crate::i18n::tr(title)).build();
            if !description.is_empty() {
                group.set_description(Some(crate::i18n::tr(description)));
            }
            let mut any = false;
            // Without quotas snapper cannot apply the space limits: `snapper setup-quota`
            if fields.iter().any(|f| f.key == "SPACE_LIMIT")
                && config.attrs.get("QGROUP").is_none_or(|q| q.trim().is_empty())
            {
                group.add(&quota_row(&ui, &cfg, &config.subvolume));
                any = true;
            }
            for field in fields.iter() {
                // The templates do not include those with a choice: snapper uses the first value
                let unset = String::new();
                let value = config.attrs.get(field.key).or(matches!(field.kind, Kind::Choice(_)).then_some(&unset));
                if let Some(value) = value {
                    group.add(&field_row(field, value, &pending, &invalid));
                    any = true;
                }
            }
            if any {
                page.add(&group);
            }
        }

        // ── Danger zone ──
        let danger = adw::PreferencesGroup::new();
        let delete_row = adw::ActionRow::builder()
            .title(crate::i18n::tr("Delete configuration"))
            .subtitle(crate::i18n::tr("All its snapshots will also be deleted"))
            .build();
        let delete_btn = gtk::Button::builder()
            .label(crate::i18n::tr("Delete"))
            .valign(gtk::Align::Center)
            .css_classes(["destructive-action"])
            .build();
        delete_row.add_suffix(&delete_btn);
        danger.add(&delete_row);
        page.add(&danger);

        dialog.add(&page);

        {
            let (ui, weak, cfg, pending) = (ui.clone(), dialog.downgrade(), cfg.clone(), pending.clone());
            delete_btn.connect_clicked(move |_| {
                let Some(dialog) = weak.upgrade() else { return };
                let (ui, cfg, pending) = (ui.clone(), cfg.clone(), pending.clone());
                glib::spawn_future_local(async move {
                    match confirm_delete_config(&ui, &dialog, &cfg).await {
                        Some(Ok(())) => {
                            pending.borrow_mut().clear();
                            dialog.close();
                        }
                        Some(Err(e)) => dialog.add_toast(adw::Toast::new(&e)),
                        None => (),
                    }
                });
            });
        }

        // Valid changes are applied together on close.
        {
            let ui = ui.clone();
            dialog.connect_closed(move |_| {
                let changes = std::mem::take(&mut *pending.borrow_mut());
                let bad: Vec<&str> = invalid.borrow().iter().copied().collect();
                if !bad.is_empty() {
                    ui.toast(&crate::trf!("Not saved (invalid value): {arg0}", arg0 = bad.join(", ")));
                }
                if changes.is_empty() {
                    return;
                }
                let (ui, cfg, subvolume) = (ui.clone(), cfg.clone(), config.subvolume.clone());
                let working = window::working(&ui);
                glib::spawn_future_local(async move {
                    let _working = working;
                    match snapper::set_config(&cfg, &subvolume, &changes).await {
                        Ok(()) => {
                            ui.toast(crate::i18n::tr("Settings saved"));
                            // The user may have gained or lost access to the snapshots
                            if changes.keys().any(|k| k.starts_with("ALLOW_") || k == "SYNC_ACL") {
                                window::load_configs(&ui, None);
                            }
                        }
                        Err(e) => ui.not_saved(&crate::trf!("Could not save settings: {e}", e = e)),
                    }
                });
            });
        }

        dialog.present(Some(&ui.window));
    });
}

// ── Routines ────────────────────────────────────────────────────────

/// Reads the state again and sets the text and the controls as they really
/// are. If systemd is still starting or stopping it, checks again
/// until it finishes (as long as the row is still shown).
fn routine_refresher(
    sd: &Systemd,
    r: &'static systemd::Routine,
    row: &adw::ActionRow,
    sw: &gtk::Switch,
    run: Option<&gtk::Button>,
    reverting: &Rc<Cell<bool>>,
    busy: &Rc<Cell<bool>>,
) -> Rc<dyn Fn()> {
    let (row, sd, sw, run, reverting, busy) =
        (row.downgrade(), sd.clone(), sw.downgrade(), run.map(|r| r.downgrade()), reverting.clone(), busy.clone());
    Rc::new(move || {
        let (Some(row), Some(sw)) = (row.upgrade(), sw.upgrade()) else { return };
        let run = run.as_ref().and_then(|r| r.upgrade());
        let (sd, reverting, busy) = (sd.clone(), reverting.clone(), busy.clone());
        glib::spawn_future_local(async move {
            let mut st = sd.status(r.timer).await;
            for _ in 0..120 {
                if st.transient.is_none() || row.root().is_none() {
                    break;
                }
                row.set_subtitle(&format!("{}\n{}", crate::i18n::tr(r.description), status_text(&st)));
                sw.set_sensitive(false);
                if let Some(run) = &run {
                    run.set_sensitive(false);
                }
                glib::timeout_future(std::time::Duration::from_millis(500)).await;
                st = sd.status(r.timer).await;
            }
            row.set_subtitle(&format!("{}\n{}", crate::i18n::tr(r.description), status_text(&st)));
            let on = st.enabled && st.active;
            reverting.set(true);
            sw.set_active(on);
            sw.set_state(on);
            reverting.set(false);
            let usable = controls_usable(&st, busy.get());
            sw.set_sensitive(usable);
            if let Some(run) = &run {
                run.set_sensitive(usable);
            }
        });
    })
}

fn routine_row(ui: &Rc<Ui>, sd: &Systemd, r: &'static systemd::Routine, st: TimerStatus) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(crate::i18n::tr(r.title))
        .subtitle(format!("{}\n{}", crate::i18n::tr(r.description), status_text(&st)))
        .subtitle_lines(3)
        .build();

    let sw = gtk::Switch::builder()
        .valign(gtk::Align::Center)
        .active(st.enabled && st.active)
        .sensitive(controls_usable(&st, false))
        .build();
    let run = (r.can_run_now && st.installed).then(|| {
        gtk::Button::builder()
            .icon_name("media-playback-start-symbolic")
            .tooltip_text(crate::i18n::tr("Run now"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .sensitive(controls_usable(&st, false))
            .build()
    });
    // While the switch is set from the state that was read (not a user change)
    let reverting = Rc::new(Cell::new(false));
    // A command from this row is running (enable, disable or run):
    // the controls stay locked until it finishes
    let busy = Rc::new(Cell::new(false));

    let refresh = routine_refresher(sd, r, &row, &sw, run.as_ref(), &reverting, &busy);

    if let Some(run) = &run {
        let (ui, sd, sw, busy, refresh) = (ui.clone(), sd.clone(), sw.downgrade(), busy.clone(), refresh.clone());
        run.connect_clicked(move |b| {
            let Some(sw) = sw.upgrade() else { return };
            // The cleanup may delete snapshots of any of them: nothing else meanwhile
            let mut locks = None;
            if r.service == "snapper-cleanup.service" {
                let all: Vec<String> = ui.configs.borrow().iter().map(|c| c.name.clone()).collect();
                locks = window::lock_configs(&ui, &all);
                if locks.is_none() {
                    return;
                }
            }
            let (ui, sd, busy, refresh, b) = (ui.clone(), sd.clone(), busy.clone(), refresh.clone(), b.clone());
            busy.set(true);
            b.set_sensitive(false);
            sw.set_sensitive(false);
            let working = window::working(&ui);
            glib::spawn_future_local(async move {
                let started = sd.run_now(r.service).await;
                drop(working);
                match started {
                    Ok(()) => {
                        ui.toast(&crate::trf!("“{arg0}” running", arg0 = crate::i18n::tr(r.title)));
                        match sd.ended(r.service).await {
                            Ok(true) => {}
                            Ok(false) => ui.toast(&crate::trf!("“{arg0}” ended with errors", arg0 = crate::i18n::tr(r.title))),
                            Err(e) => ui.toast(&crate::trf!("Could not verify the resulting status: {e}", e = e)),
                        }
                    }
                    Err(e) => ui.toast(crate::privileged::display_error(&e)),
                }
                drop(locks);
                busy.set(false);
                refresh();
            });
        });
        row.add_suffix(run);
    }

    row.add_suffix(&sw);
    row.set_activatable_widget(Some(&sw));

    let (ui, sd, run) = (ui.clone(), sd.clone(), run.as_ref().map(|r| r.downgrade()));
    sw.connect_state_set(move |sw, want| {
        if reverting.get() {
            return glib::Propagation::Proceed;
        }
        let (ui, sd, sw, run, busy, refresh) =
            (ui.clone(), sd.clone(), sw.clone(), run.as_ref().and_then(|r| r.upgrade()), busy.clone(), refresh.clone());
        busy.set(true);
        sw.set_sensitive(false);
        if let Some(run) = &run {
            run.set_sensitive(false);
        }
        let working = window::working(&ui);
        glib::spawn_future_local(async move {
            let _working = working;
            // systemd accepting the command is not enough: wait until it is done
            // (it queues it) and check how it ended up
            let res = match sd.set_enabled(r.timer, want).await {
                Ok(()) => {
                    let sd2 = sd.clone();
                    systemd::settle(move || { let sd = sd2.clone(); async move { sd.status(r.timer).await } }, want, 20, std::time::Duration::from_millis(250)).await
                }
                Err(e) => Err(crate::privileged::display_error(&e).to_owned()),
            };
            if let Err(e) = res {
                ui.not_saved(&e);
            }
            busy.set(false);
            // The switch and the text, as they really are (successful or not)
            refresh();
        });
        glib::Propagation::Stop
    });

    row
}

pub fn routines_dialog(ui: &Rc<Ui>) {
    let ui = ui.clone();
    glib::spawn_future_local(async move {
        let dialog = adw::PreferencesDialog::builder().title(crate::i18n::tr("Automatic routines")).build();
        let page = adw::PreferencesPage::new();

        let timers = adw::PreferencesGroup::builder()
            .title(crate::i18n::tr("Timers"))
            .description(crate::i18n::tr("systemd routines. They apply to all configurations."))
            .build();
        page.add(&timers);

        match Systemd::connect().await {
            Ok(sd) => {
                for r in systemd::ROUTINES {
                    let st = sd.status(r.timer).await;
                    timers.add(&routine_row(&ui, &sd, r, st));
                }
            }
            Err(e) => timers.add(&info_row(crate::i18n::tr("systemd is not available"), &e.to_string())),
        }

        // TIMELINE_CREATE of each configuration
        let pending: Rc<RefCell<HashMap<(String, String), bool>>> = Rc::default();
        if let Some(proxy) = ui.proxy() {
            let per_config = adw::PreferencesGroup::builder()
                .title(crate::i18n::tr("Timeline snapshots per configuration"))
                .description(crate::i18n::tr("The routine only creates snapshots for configurations enabled here."))
                .build();
            let configs = ui.configs.borrow().clone();
            for c in configs {
                let Ok(full) = proxy.get_config(&c.name).await else { continue };
                let Some(on) = full.attrs.get("TIMELINE_CREATE").map(|v| v == "yes") else { continue };
                let row = adw::SwitchRow::builder()
                    .title(c.name.as_str())
                    .subtitle(full.subvolume.as_str())
                    .use_markup(false)
                    .active(on)
                    .build();
                let (pending, which) = (pending.clone(), (c.name.clone(), full.subvolume.clone()));
                row.connect_active_notify(move |r| {
                    let mut p = pending.borrow_mut();
                    if r.is_active() == on {
                        p.remove(&which);
                    } else {
                        p.insert(which.clone(), r.is_active());
                    }
                });
                per_config.add(&row);
            }
            page.add(&per_config);

            let ui = ui.clone();
            dialog.connect_closed(move |_| {
                let changes = std::mem::take(&mut *pending.borrow_mut());
                if changes.is_empty() {
                    return;
                }
                let ui = ui.clone();
                let working = window::working(&ui);
                glib::spawn_future_local(async move {
                    let _working = working;
                    let mut errors = Vec::new();
                    for ((cfg, subvolume), on) in changes {
                        let kv = HashMap::from([(
                            "TIMELINE_CREATE".to_string(),
                            if on { "yes" } else { "no" }.to_string(),
                        )]);
                        if let Err(e) = snapper::set_config(&cfg, &subvolume, &kv).await {
                            errors.push(format!("{cfg}: {e}"));
                        }
                    }
                    if errors.is_empty() {
                        ui.toast(crate::i18n::tr("Settings saved"));
                    } else {
                        ui.not_saved(&errors.join(" · "));
                    }
                });
            });
        }

        dialog.add(&page);
        dialog.present(Some(&ui.window));
    });
}

// ── New configuration ───────────────────────────────────────────────

/// Lists the subvolumes; choosing one fills in the path and, if it was not typed, the name.
fn subvolume_button(subvolumes: &[String], path: &adw::EntryRow, name: &adw::EntryRow) -> gtk::MenuButton {
    let menu = gio::Menu::new();
    for subvolume in subvolumes {
        let item = gio::MenuItem::new(Some(&subvolume.replace('_', "__")), None);
        item.set_action_and_target_value(Some("subvolume.choose"), Some(&subvolume.to_variant()));
        menu.append_item(&item);
    }
    let label = crate::i18n::tr("Subvolumes without configuration");
    let button = gtk::MenuButton::builder()
        .icon_name("pan-down-symbolic")
        .tooltip_text(label)
        .menu_model(&menu)
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    button.update_property(&[gtk::accessible::Property::Label(label)]);
    let choose = gio::SimpleAction::new("choose", Some(glib::VariantTy::STRING));
    let (path, name, suggested) = (path.downgrade(), name.downgrade(), RefCell::new(String::new()));
    choose.connect_activate(move |_, chosen| {
        let (Some(path), Some(name), Some(chosen)) =
            (path.upgrade(), name.upgrade(), chosen.and_then(|v| v.get::<String>())) else { return };
        path.set_text(&chosen);
        if name.text().is_empty() || name.text() == *suggested.borrow() {
            suggested.replace(config_name(&chosen));
            name.set_text(&suggested.borrow());
        }
    });
    let actions = gio::SimpleActionGroup::new();
    actions.add_action(&choose);
    button.insert_action_group("subvolume", Some(&actions));
    button
}

async fn confirm_adopt(ui: &Rc<Ui>, subvolume: &str) -> bool {
    use crate::i18n::tr;
    let dialog = adw::AlertDialog::new(
        Some(tr("Use the existing subvolume?")),
        Some(&crate::trf!("“{path}” is an empty subvolume that is already mounted. It will be unmounted for a moment so that Snapper can create the configuration, and mounted again. The snapshots will be saved in it.", path = snapshots_path(subvolume))),
    );
    dialog.add_responses(&[("cancel", tr("_Cancel")), ("create", tr("_Create"))]);
    dialog.set_response_appearance("create", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("create"));
    dialog.set_close_response("cancel");
    dialog.choose_future(Some(&ui.window)).await == "create"
}

pub fn new_config_dialog(ui: &Rc<Ui>) {
    let name = adw::EntryRow::builder().title(crate::i18n::tr("Name (e.g. home)")).activates_default(true).build();
    let path = adw::EntryRow::builder()
        .title(crate::i18n::tr("Path (e.g. /home)"))
        .activates_default(true)
        .build();
    let fields = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    fields.append(&path);
    fields.append(&name);
    let subvolumes = snapper::unconfigured_subvolumes(&ui.configs.borrow());
    if !subvolumes.is_empty() {
        path.add_suffix(&subvolume_button(&subvolumes, &path, &name));
    }
    let templates = snapper::templates();
    let names: Vec<&str> = templates.iter().map(String::as_str).collect();
    let template = adw::ComboRow::builder()
        .title(crate::i18n::tr("Template"))
        .model(&gtk::StringList::new(&names))
        .build();
    let choice = templates.len() > 1;
    if choice {
        fields.append(&template);
    }

    let dialog = adw::AlertDialog::new(
        Some(crate::i18n::tr("New configuration")),
        Some(if choice {
            crate::i18n::tr("The path must be a Btrfs subvolume or the mount point of a thin-provisioned LVM volume.")
        } else {
            crate::i18n::tr("The “default” template will be used. The path must be a Btrfs subvolume or the mount point of a thin-provisioned LVM volume.")
        }),
    );
    dialog.add_responses(&[("cancel", crate::i18n::tr("_Cancel")), ("create", crate::i18n::tr("_Create"))]);
    dialog.set_response_appearance("create", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("create"));
    dialog.set_close_response("cancel");
    dialog.set_response_enabled("create", false);
    let entry = |title| adw::EntryRow::builder().title(title).activates_default(true).build();
    let (users, groups) = (entry(crate::i18n::tr("Users")), entry(crate::i18n::tr("Groups")));
    // Only matters with someone to give access to
    let files = adw::SwitchRow::builder()
        .title(crate::i18n::tr("Grant access to the .snapshots folder"))
        .subtitle(crate::i18n::tr("Required to explore and view differences"))
        .active(true)
        .sensitive(false)
        .build();
    for row in [&users, &groups] {
        row.connect_changed(glib::clone!(#[weak] users, #[weak] groups, #[weak] files, move |_| {
            files.set_sensitive(!access_changes(&users.text(), &groups.text(), true).is_empty());
        }));
    }
    let access = adw::PreferencesGroup::builder()
        .title(crate::i18n::tr("Access"))
        .description(crate::i18n::tr("Users and groups that can use this configuration without being root"))
        .build();
    access.add(&users);
    access.add(&groups);
    access.add(&files);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 18);
    content.append(&fields);
    content.append(&access);
    dialog.set_extra_child(Some(&content));

    let validate = {
        let (dialog, name, path) = (dialog.downgrade(), name.downgrade(), path.downgrade());
        move || {
            let (Some(dialog), Some(name), Some(path)) = (dialog.upgrade(), name.upgrade(), path.upgrade()) else { return };
            dialog.set_response_enabled("create", can_create(&name.text(), &path.text()));
        }
    };
    {
        let v = validate.clone();
        name.connect_changed(move |_| v());
    }
    path.connect_changed(move |_| validate());

    let ui = ui.clone();
    glib::spawn_future_local(async move {
        if dialog.choose_future(Some(&ui.window)).await != "create" {
            return;
        }
        let (n, p) = (name.text().to_string(), clean_path(&path.text()).to_owned());
        let fstype = std::fs::read("/proc/self/mountinfo").ok().and_then(|m| snapper::lvm_fstype(&m, &p));
        let template = templates.get(template.selected() as usize).map_or("default", String::as_str);
        let _working;
        let created = match snapper::snapshots_dir(&p) {
            snapper::SnapshotsDir::Missing => {
                _working = window::working(&ui);
                snapper::create_config(&n, &p, template, fstype.as_deref()).await
            }
            snapper::SnapshotsDir::Adoptable => {
                if !confirm_adopt(&ui, &p).await {
                    return;
                }
                _working = window::working(&ui);
                snapper::create_config_adopting(&n, &p, template).await
            }
            snapper::SnapshotsDir::Occupied => {
                let dialog = adw::AlertDialog::new(
                    Some(crate::i18n::tr("New configuration")),
                    Some(&crate::trf!("“{path}” already exists, and Snapper needs to create it. If you do not need what it contains, rename or delete it and try again.", path = snapshots_path(&p))),
                );
                dialog.add_response("close", crate::i18n::tr("_OK"));
                dialog.present(Some(&ui.window));
                return;
            }
        };
        match created {
            Ok(()) => {
                ui.toast(&crate::trf!("Configuration “{n}” created", n = n));
                let access = access_changes(&users.text(), &groups.text(), files.is_active());
                if !access.is_empty() {
                    if let Err(e) = snapper::set_config(&n, &p, &access).await {
                        ui.not_saved(&crate::trf!("Could not save settings: {e}", e = e));
                    }
                }
                window::load_configs(&ui, Some(n));
            }
            Err(e) => ui.not_saved(&e),
        }
    });
}

// ── Edit snapshot ───────────────────────────────────────────────────


/// Snapshot properties: what cannot be changed (number, dates, user, type)
/// and the editable fields (description, cleanup, “Important”, user data
/// and read-only), saved together with “Save”.
pub fn snapshot_properties_dialog(ui: &Rc<Ui>, cfg: &str, pre: &Snapshot, post: &Option<Snapshot>) {
    snapshot_properties_dialog_for(ui, &ui.window, cfg, pre, post);
}

/// Reads whether the snapshot is read-only, which may also find out that it is not there anymore.
fn show_read_only(
    proxy: &snapper::SnapperProxy<'static>,
    cfg: &str,
    pre: &Snapshot,
    read_only: &adw::SwitchRow,
    was: &Rc<Cell<Option<bool>>>,
    dialog: &adw::AlertDialog,
    fields: &gtk::ListBox,
) {
    let (proxy, cfg, shown, read_only, was) = (proxy.clone(), cfg.to_string(), pre.clone(), read_only.clone(), was.clone());
    let (dialog, fields) = (dialog.downgrade(), fields.downgrade());
    glib::spawn_future_local(async move {
        match snapper::is_read_only(&proxy, &cfg, &shown).await {
            Ok(ro) => {
                was.set(Some(ro));
                read_only.set_active(ro);
                read_only.set_sensitive(true);
            }
            Err(e) => {
                read_only.set_visible(false);
                // What is shown is not there anymore, so nothing can be saved
                if let (true, Some(dialog), Some(fields)) = (snapper::is_changed(&e), dialog.upgrade(), fields.upgrade()) {
                    dialog.set_body(&snapper::describe_error(&e));
                    fields.set_sensitive(false);
                    dialog.set_response_enabled("save", false);
                }
            }
        }
    });
}

async fn save_properties(
    ui: &Rc<Ui>, cfg: &str, pre: &Snapshot, post: &Option<Snapshot>, edit: &SnapshotEdit, ro_change: Option<bool>,
) {
    // One modification at a time per configuration (also with restoring,
    // deleting or changing the cleanup): two that read the same data
    // at the same time would overwrite each other when saving
    let Some(_lock) = window::lock_config(ui, cfg) else { return };
    let (proxy, _held) = match snapper::hold(cfg).await {
        Ok(held) => held,
        Err(e) => return ui.toast(&e),
    };
    let snaps: Vec<(Snapshot, bool)> =
        std::iter::once((pre.clone(), true)).chain(post.iter().map(|p| (p.clone(), false))).collect();
    if let Err(e) = save_edit(&proxy, cfg, &snaps, edit, ro_change).await {
        window::reload(ui); // one of a pair may have been saved
        return ui.toast(&snapper::describe_error(&e));
    }
    ui.toast(crate::i18n::tr("Snapshot updated"));
    // The open snapshot page shows the old data: back to the updated list
    ui.close_detail_of(cfg, &std::iter::once(pre).chain(post).collect::<Vec<_>>());
    window::reload(ui);
}

pub(crate) fn snapshot_properties_dialog_for(
    ui: &Rc<Ui>, parent: &impl IsA<gtk::Widget>, cfg: &str, pre: &Snapshot, post: &Option<Snapshot>,
) {
    let Some(proxy) = ui.proxy() else { return };

    // One list, like that of a new snapshot: first what cannot be changed
    let fields = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let info = |title: &str, value: &str| fields.append(&crate::widgets::info_row(title, value));
    info(crate::i18n::tr("Number"), &crate::listing::numbers_label(pre, post));
    info(crate::i18n::tr("Date"), &crate::listing::fmt_date(pre.date));
    if let Some(p) = post {
        info(crate::i18n::tr("Date (post)"), &crate::listing::fmt_date(p.date));
    }
    info(crate::i18n::tr("User"), &crate::listing::fmt_user(pre.user));
    info(crate::i18n::tr("Type"), if post.is_some() { snapper::pair_label() } else { pre.kind_label() });

    let desc = adw::EntryRow::builder()
        .title(crate::i18n::tr("Description"))
        .text(crate::changes::display(&pre.description))
        .activates_default(true)
        .build();
    // If the snapshot has an algorithm we do not know, it is kept as an option
    let mut values: Vec<String> = snapper::CLEANUP_ALGORITHMS.iter().map(|c| c.0.to_string()).collect();
    let mut labels: Vec<String> = snapper::CLEANUP_ALGORITHMS.iter().map(|c| crate::i18n::tr(c.2).to_string()).collect();
    if !values.contains(&pre.cleanup) {
        values.push(pre.cleanup.clone());
        labels.push(crate::trf!("Other: {arg0}", arg0 = pre.cleanup));
    }
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let initial_cleanup = values.iter().position(|v| *v == pre.cleanup).unwrap_or(0) as u32;
    let cleanup = adw::ComboRow::builder()
        .title(crate::i18n::tr("Cleanup"))
        .model(&gtk::StringList::new(&labels))
        .selected(initial_cleanup)
        .build();
    let initial_important = is_important(pre);
    let important = adw::SwitchRow::builder()
        .title(crate::i18n::tr("Important"))
        .subtitle(crate::i18n::tr("Counts towards “Maximum important”"))
        .active(initial_important)
        .build();
    // User data (that of the “pre” in a pair), as in `snapper modify --userdata`
    let ud_text = snapper::editable_userdata(&pre.userdata);
    let userdata = crate::widgets::userdata_row(ud_text.as_deref().unwrap_or(""));
    if ud_text.is_none() {
        // With commas or “=” in the keys they cannot be written on one line without
        // breaking them: the row is locked and the values are shown above
        userdata.set_title(crate::i18n::tr("User data contains commas; edit it using snapper"));
        userdata.set_sensitive(false);
        let mut entries: Vec<_> = pre.userdata.iter().filter(|(k, _)| *k != "important").collect();
        entries.sort();
        for (k, v) in entries {
            info(k, v);
        }
    }
    // Read-only: snapperd is queried; if it does not support it, the row is hidden
    let read_only = adw::SwitchRow::builder()
        .title(crate::i18n::tr("Read-only"))
        .subtitle(crate::i18n::tr("Disable to allow modifications to the snapshot"))
        .sensitive(false)
        .build();
    for w in [
        desc.upcast_ref::<gtk::Widget>(),
        cleanup.upcast_ref(),
        important.upcast_ref(),
        userdata.upcast_ref(),
        read_only.upcast_ref(),
    ] {
        fields.append(w);
    }
    let was_read_only = Rc::new(Cell::new(None::<bool>));
    let dialog = adw::AlertDialog::new(Some(crate::i18n::tr("Properties")), None);
    dialog.add_responses(&[("cancel", crate::i18n::tr("_Cancel")), ("save", crate::i18n::tr("_Save"))]);
    dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("save"));
    dialog.set_close_response("cancel");
    dialog.set_extra_child(Some(&fields));
    show_read_only(&proxy, cfg, pre, &read_only, &was_read_only, &dialog, &fields);
    {
        let d = dialog.downgrade();
        userdata.connect_changed(move |r| {
            if let Some(d) = d.upgrade() {
                d.set_response_enabled("save", snapper::parse_userdata(&r.text()).is_ok());
            }
        });
    }

    let (ui2, cfg, pre, post) = (ui.clone(), cfg.to_string(), pre.clone(), post.clone());
    dialog.connect_response(Some("save"), move |_, _| {
        let ui = ui2.clone();
        let typed = userdata.is_sensitive().then(|| userdata.text());
        let cleanup = values[cleanup.selected() as usize].as_str();
        let Some(edit) = SnapshotEdit::of(&pre, &desc.text(), cleanup, important.is_active(), typed.as_deref()) else { return };
        let ro_change = was_read_only.get().filter(|was| *was != read_only.is_active()).map(|_| read_only.is_active());
        // Nothing changed: just close, staying where the user was
        if edit.is_empty() && ro_change.is_none() {
            return;
        }
        let (cfg, pre, post) = (cfg.clone(), pre.clone(), post.clone());
        glib::spawn_future_local(async move {
            save_properties(&ui, &cfg, &pre, &post, &edit, ro_change).await;
        });
    });
    dialog.present(Some(parent));
}
