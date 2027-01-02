//! One operation at a time for each configuration, and what closing the window waits for.

use super::*;

/// Reservation of a configuration for a destructive operation (restore,
/// rollback, deleting snapshots or the configuration). It is released when
/// dropped (also if the operation ends with an error or a `return`).
pub(crate) struct ConfigLock {
    pub(crate) ui: Rc<Ui>,
    pub(crate) cfg: String,
}

impl Drop for ConfigLock {
    fn drop(&mut self) {
        self.ui.busy_configs.borrow_mut().remove(&self.cfg);
        show_busy(&self.ui, &self.cfg);
    }
}

/// `None` (and a warning) if another operation is already running on that configuration.
pub(crate) fn lock_config(ui: &Rc<Ui>, cfg: &str) -> Option<ConfigLock> {
    if ui.busy_configs.borrow_mut().insert(cfg.to_string()) {
        show_busy(ui, cfg);
        Some(ConfigLock { ui: ui.clone(), cfg: cfg.to_string() })
    } else {
        ui.toast(&crate::trf!("An operation is already in progress in “{cfg}”; wait for it to finish", cfg = cfg));
        None
    }
}

/// Something is being saved: closing the window waits for it until this is dropped.
pub(crate) struct Working(Rc<Ui>);

impl Drop for Working {
    fn drop(&mut self) {
        self.0.working.set(self.0.working.get() - 1);
    }
}

pub(crate) fn working(ui: &Rc<Ui>) -> Working {
    ui.working.set(ui.working.get() + 1);
    Working(ui.clone())
}

/// Same for several: all of them or none.
pub(crate) fn lock_configs(ui: &Rc<Ui>, configs: &[String]) -> Option<Vec<ConfigLock>> {
    configs.iter().map(|cfg| lock_config(ui, cfg)).collect()
}
