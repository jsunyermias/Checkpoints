//! Snapper routines: the systemd timers shipped with its packages.
//! D-Bus to query and the shared session to modify the routines.

use zbus::zvariant::OwnedObjectPath;
use zbus::{proxy, Connection};

#[proxy(
    interface = "org.freedesktop.systemd1.Manager",
    default_service = "org.freedesktop.systemd1",
    default_path = "/org/freedesktop/systemd1",
    gen_blocking = false
)]
pub trait Manager {
    fn get_unit_file_state(&self, file: &str) -> zbus::Result<String>;

    fn load_unit(&self, name: &str) -> zbus::Result<OwnedObjectPath>;

}

#[proxy(
    interface = "org.freedesktop.systemd1.Unit",
    default_service = "org.freedesktop.systemd1",
    gen_blocking = false
)]
pub trait Unit {
    #[zbus(property)]
    fn active_state(&self) -> zbus::Result<String>;
    /// 0 if nothing is queued for it.
    #[zbus(property)]
    fn job(&self) -> zbus::Result<(u32, zbus::zvariant::OwnedObjectPath)>;
}

#[proxy(
    interface = "org.freedesktop.systemd1.Timer",
    default_service = "org.freedesktop.systemd1",
    gen_blocking = false
)]
pub trait Timer {
    /// µs since the epoch; 0 if there is no next run.
    #[zbus(property)]
    fn next_elapse_u_sec_realtime(&self) -> zbus::Result<u64>;

    /// For monotonic timers (OnBootSec…, like snapper-boot.timer):
    /// µs of CLOCK_MONOTONIC; 0 if none.
    #[zbus(property)]
    fn next_elapse_u_sec_monotonic(&self) -> zbus::Result<u64>;

    /// µs since the epoch; 0 if it has never fired.
    #[zbus(property)]
    fn last_trigger_u_sec(&self) -> zbus::Result<u64>;
}

pub struct Routine {
    pub timer: &'static str,
    pub service: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub can_run_now: bool,
}

pub const ROUTINES: &[Routine] = &[
    Routine {
        timer: "snapper-timeline.timer",
        service: "snapper-timeline.service",
        title: crate::i18n::mark("Timeline snapshots"),
        description: crate::i18n::mark("Creates snapshots in configurations with “Create timeline snapshots” enabled"),
        can_run_now: true,
    },
    Routine {
        timer: "snapper-cleanup.timer",
        service: "snapper-cleanup.service",
        title: crate::i18n::mark("Automatic cleanup"),
        description: crate::i18n::mark("Deletes excess snapshots according to each configuration's limits"),
        can_run_now: true,
    },
    Routine {
        timer: "snapper-boot.timer",
        service: "snapper-boot.service",
        title: crate::i18n::mark("Snapshot at boot"),
        description: crate::i18n::mark("Creates a snapshot of “root” at every boot"),
        can_run_now: false,
    },
];

#[derive(Debug, Clone, Default)]
pub struct TimerStatus {
    pub installed: bool,
    pub enabled: bool,
    pub active: bool,
    /// seconds since the epoch
    pub next: Option<i64>,
    pub last: Option<i64>,
    /// The state could not be read (systemd did not respond, for
    /// example): it is unknown, which is not the same as “not installed”.
    pub error: Option<String>,
    /// systemd is still starting or stopping it (“activating”,
    /// “deactivating”…): neither running nor stopped yet.
    pub transient: Option<String>,
}

/// How a service that was started ended, or `None` if it has not. Until its job is done it has not
/// even started; then it is “active” while its program runs.
fn outcome(job: u32, state: &str) -> Option<bool> {
    match state {
        _ if job != 0 => None,
        "inactive" => Some(true),
        "failed" => Some(false),
        _ => None,
    }
}

/// systemd states that are an intermediate step, not a result.
fn is_transient(state: &str) -> bool {
    matches!(state, "activating" | "deactivating" | "reloading" | "refreshing")
}

impl TimerStatus {
    /// Did it end up as requested? systemd not returning an error when enabling or
    /// disabling it is not enough: read it again and check that it is enabled
    /// and running (or disabled and stopped).
    pub fn verify(&self, want: bool) -> Result<(), String> {
        if let Some(e) = &self.error {
            return Err(crate::trf!("Could not verify the resulting status: {e}", e = e));
        }
        if !self.installed {
            return Err(crate::i18n::tr("systemd reported no error, but the routine does not appear to be installed").into());
        }
        if let Some(s) = &self.transient {
            return Err(crate::trf!("systemd has not finished yet (the routine is “{s}”)", s = s));
        }
        match (self.enabled == want, self.active == want) {
            (true, true) => Ok(()),
            _ if want => Err(crate::i18n::tr("systemd reported no error, but the routine is not enabled and running").into()),
            _ => Err(crate::i18n::tr("systemd reported no error, but the routine is not disabled and stopped").into()),
        }
    }
}

/// Waits until the routine ends up as requested. systemd queues the start or
/// the stop: accepting the command does not mean it is already done. The
/// state is read (`read`) up to `attempts` times, with `pause` between reads; if
/// it cannot be read, it stops right away.
pub async fn settle<F, Fut>(mut read: F, want: bool, attempts: u32, pause: std::time::Duration) -> Result<(), String>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = TimerStatus>,
{
    let mut last = Err(crate::i18n::tr("Could not verify the resulting status").to_string());
    for i in 0..attempts {
        let st = read().await;
        last = st.verify(want);
        if last.is_ok() || st.error.is_some() {
            return last;
        }
        if i + 1 < attempts {
            gtk::glib::timeout_future(pause).await;
        }
    }
    last
}

/// Does the error say that the unit does not exist (is not installed)?
fn not_installed(e: &zbus::Error) -> bool {
    matches!(e, zbus::Error::MethodError(name, _, _)
        if matches!(name.as_str(), "org.freedesktop.systemd1.NoSuchUnit" | "org.freedesktop.DBus.Error.FileNotFound"))
}

#[derive(Clone)]
pub struct Systemd {
    conn: Connection,
    pub manager: ManagerProxy<'static>,
}

fn usec(v: u64) -> Option<i64> {
    (v != 0 && v != u64::MAX).then_some((v / 1_000_000) as i64)
}

impl Systemd {
    pub async fn connect() -> zbus::Result<Self> {
        let conn = Connection::system().await?;
        let manager = ManagerProxy::new(&conn).await?;
        Ok(Self { conn, manager })
    }

    pub async fn status(&self, timer: &str) -> TimerStatus {
        let state = match self.manager.get_unit_file_state(timer).await {
            Ok(s) => s,
            Err(e) if not_installed(&e) => return TimerStatus::default(),
            Err(e) => return TimerStatus { error: Some(e.to_string()), ..Default::default() },
        };
        let mut st = TimerStatus {
            installed: true,
            enabled: state.starts_with("enabled") || state == "static" || state == "linked",
            ..Default::default()
        };
        // If the unit cannot be loaded or its state read, it is unknown (it is not
        // that it is stopped)
        let path = match self.manager.load_unit(timer).await {
            Ok(p) => p,
            Err(e) => return TimerStatus { error: Some(e.to_string()), ..st },
        };
        {
            let unit = match UnitProxy::builder(&self.conn).path(path.clone()) {
                Ok(b) => b.build().await,
                Err(e) => Err(e),
            };
            match unit {
                Ok(unit) => match unit.active_state().await {
                    Ok(s) => {
                        st.active = s == "active";
                        st.transient = is_transient(&s).then_some(s);
                    }
                    Err(e) => st.error = Some(e.to_string()),
                },
                Err(e) => st.error = Some(e.to_string()),
            }
            if let Ok(b) = TimerProxy::builder(&self.conn).path(path) {
                if let Ok(t) = b.build().await {
                    st.next = t.next_elapse_u_sec_realtime().await.ok().and_then(usec);
                    if st.next.is_none() {
                        // Converts the monotonic clock to a date: now + the remaining time
                        if let Some(mono) = t.next_elapse_u_sec_monotonic().await.ok().filter(|v| *v != 0 && *v != u64::MAX) {
                            let left = mono as i64 - gtk::glib::monotonic_time();
                            st.next = Some((gtk::glib::real_time() + left) / 1_000_000);
                        }
                    }
                    st.last = t.last_trigger_u_sec().await.ok().and_then(usec);
                }
            }
        }
        st
    }

    /// Equivalent to `systemctl enable --now` / `systemctl disable --now`.
    pub async fn set_enabled(&self, timer: &str, on: bool) -> Result<(), String> {
        let action = if on { "enable" } else { "disable" };
        crate::privileged::run_as_admin(&["systemctl", action, "--now", timer]).await.map(|_| ())
    }

    pub async fn run_now(&self, service: &str) -> Result<(), String> {
        crate::privileged::run_as_admin(&["systemctl", "start", "--no-block", service]).await.map(|_| ())
    }

    /// Waits until a service that was started ends. Returns whether it went well.
    pub async fn ended(&self, service: &str) -> zbus::Result<bool> {
        let path = self.manager.load_unit(service).await?;
        // The state is asked each time: nobody else keeps it up to date
        let unit = UnitProxy::builder(&self.conn).path(path)?
            .cache_properties(zbus::proxy::CacheProperties::No).build().await?;
        loop {
            // In this order: a job that ends in between has already changed the state
            let (job, _) = unit.job().await?;
            if let Some(well) = outcome(job, &unit.active_state().await?) {
                return Ok(well);
            }
            gtk::glib::timeout_future(std::time::Duration::from_millis(500)).await;
        }
    }
}


pub(crate) fn fmt_relative(ts: i64) -> String {
    let now = gtk::glib::real_time() / 1_000_000;
    let d = ts - now;
    let a = d.abs();
    let s = if a < 60 {
        return if d >= 0 { crate::i18n::tr("now").into() } else { crate::i18n::tr("a moment ago").into() };
    } else if a < 3600 {
        format!("{} min", a / 60)
    } else if a < 86_400 {
        format!("{} h", a / 3600)
    } else {
        crate::trf!("{arg0} days", arg0 = a / 86_400)
    };
    if d >= 0 { crate::trf!("in {s}", s = s) } else { crate::trf!("{s} ago", s = s) }
}

pub(crate) fn status_text(st: &TimerStatus) -> String {
    if st.error.is_some() {
        return crate::i18n::tr("Could not read its status").into();
    }
    if !st.installed {
        return crate::i18n::tr("Not installed").into();
    }
    match st.transient.as_deref() {
        Some("deactivating") => return crate::i18n::tr("Stopping…").into(),
        Some(_) => return crate::i18n::tr("Starting…").into(),
        None => {}
    }
    // “Enabled” (starts with the system) and “running” are different things
    match (st.enabled, st.active) {
        (false, false) => return crate::i18n::tr("Disabled").into(),
        (true, false) => return crate::i18n::tr("Enabled, but currently stopped").into(),
        (false, true) => return crate::i18n::tr("Running, but will not start at boot").into(),
        (true, true) => {}
    }
    let next = st.next.map(fmt_relative).unwrap_or_else(|| "—".into());
    let last = st.last.map(fmt_relative).unwrap_or_else(|| crate::i18n::tr("never").into());
    crate::trf!("Next: {next} · Last: {last}", next = next, last = last)
}

/// Can the switch and “Run now” be used? Not while the state is
/// unknown, systemd is halfway through starting or stopping it, or a command
/// from the row is already running.
pub(crate) fn controls_usable(st: &TimerStatus, busy: bool) -> bool {
    st.installed && st.error.is_none() && st.transient.is_none() && !busy
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_service_ends_when_its_program_does() {
        // Queued, starting, running and stopping
        for (job, state) in [(7, "inactive"), (7, "failed"), (7, "activating"), (0, "activating"), (0, "active"), (0, "deactivating")] {
            assert_eq!(outcome(job, state), None, "{job} {state}");
        }
        assert_eq!([outcome(0, "inactive"), outcome(0, "failed")], [Some(true), Some(false)]);
    }

    #[test]
    fn toggle_is_verified() {
        let st = |installed, enabled, active| TimerStatus { installed, enabled, active, ..Default::default() };
        assert!(st(true, true, true).verify(true).is_ok());
        assert!(st(true, false, false).verify(false).is_ok());
        // Enabled but not running (or the other way round): not “enabled”
        assert!(st(true, true, false).verify(true).is_err());
        assert!(st(true, false, true).verify(false).is_err());
        assert!(st(false, false, false).verify(false).is_err());
        // If it could not be read, it is not assumed to be done
        let unknown = TimerStatus { error: Some("no response".into()), ..st(true, true, true) };
        assert!(unknown.verify(true).is_err());
    }

    #[test]
    fn waits_for_the_queued_job() {
        let st = |enabled, active| TimerStatus { installed: true, enabled, active, ..Default::default() };
        let run = |seq: Vec<TimerStatus>, attempts| {
            let seq = std::cell::RefCell::new(seq.into_iter());
            let reads = std::cell::Cell::new(0);
            let r = gtk::glib::MainContext::new().block_on(settle(
                || {
                    reads.set(reads.get() + 1);
                    let next = seq.borrow_mut().next().unwrap_or_else(|| st(true, false));
                    async move { next }
                },
                true,
                attempts,
                std::time::Duration::from_millis(1),
            ));
            (r, reads.get())
        };
        // Enabled but still starting, and then running: fine, without an error before
        assert_eq!(run(vec![st(true, false), st(true, false), st(true, true)], 10), (Ok(()), 3));
        // Never gets there: error
        assert!(run(vec![], 4).0.is_err());
        // If it cannot be read, stop waiting
        let unknown = TimerStatus { error: Some("x".into()), ..st(true, false) };
        let (r, reads) = run(vec![unknown], 10);
        assert!(r.is_err());
        assert_eq!(reads, 1);
        // “deactivating” is not stopped: keep waiting until it is
        let stopping = TimerStatus { transient: Some("deactivating".into()), ..st(false, false) };
        let r = gtk::glib::MainContext::new().block_on(settle(
            {
                let seq = std::cell::RefCell::new(vec![stopping.clone(), stopping, st(false, false)].into_iter());
                move || {
                    let next = seq.borrow_mut().next().unwrap();
                    async move { next }
                }
            },
            false,
            10,
            std::time::Duration::from_millis(1),
        ));
        assert_eq!(r, Ok(()));
        // And if it does not finish, it is not considered stopped
        let stopping = TimerStatus { transient: Some("deactivating".into()), ..st(false, false) };
        assert!(stopping.verify(false).is_err());
    }

    #[test]
    fn not_installed_is_not_an_unknown_state() {
        let e = |name: &str| zbus::Error::MethodError(name.try_into().unwrap(), None, zbus::message::Message::method_call("/", "x").unwrap().build(&()).unwrap());
        assert!(not_installed(&e("org.freedesktop.systemd1.NoSuchUnit")));
        assert!(not_installed(&e("org.freedesktop.DBus.Error.FileNotFound")));
        assert!(!not_installed(&e("org.freedesktop.DBus.Error.NoReply")));
        assert!(!not_installed(&zbus::Error::InvalidReply));
    }

    #[test]
    fn routine_controls_wait_for_systemd() {
        let ok = TimerStatus { installed: true, enabled: true, active: true, ..Default::default() };
        assert!(controls_usable(&ok, false));
        // With a command from the row running, locked
        assert!(!controls_usable(&ok, true));
        // Halfway through stopping or starting: neither switch nor “Run now”
        let stopping = TimerStatus { transient: Some("deactivating".into()), ..ok.clone() };
        assert!(!controls_usable(&stopping, false));
        assert_eq!(status_text(&stopping), "Stopping…");
        let unknown = TimerStatus { error: Some("x".into()), ..ok };
        assert!(!controls_usable(&unknown, false));
    }
}
