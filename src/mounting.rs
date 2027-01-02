//! Mounting snapshots only while they are read.

use gtk::{gio, glib};

use crate::snapper::{self, SnapperProxy};

/// Checks that the snapshots `numbers` (0, the current system, needs nothing) are those `shown`, before
/// reading them. LVM: it also mounts them, as snapper does
/// for each of its own commands: not as a user request, so snapperd unmounts them
/// once nobody uses them. Returns the ones mounted, for [`release`]; if snapper
/// cannot mount one, its error (and nothing stays mounted), since reading the
/// empty mount point would show the versions as missing. Also if it cannot be seen from here.
pub(crate) async fn mount_for_read(proxy: &SnapperProxy<'static>, cfg: &str, shown: &snapper::Shown, numbers: &[u32]) -> zbus::Result<Vec<u32>> {
    if !shown.lvm {
        shown.only(numbers)?.check(proxy, cfg).await?;
        return Ok(Vec::new());
    }
    let mut mounted = Vec::new();
    for &n in numbers.iter().filter(|n| **n != 0) {
        if let Err(e) = snapper::mount(proxy, cfg, shown, n, false).await {
            release(proxy, cfg, mounted).await;
            return Err(e);
        }
        mounted.push(n);
    }
    Ok(mounted)
}

pub(crate) async fn release(proxy: &SnapperProxy<'static>, cfg: &str, mounted: Vec<u32>) {
    for n in mounted {
        if let Err(e) = proxy.umount_snapshot(cfg, n, false).await {
            glib::g_debug!("snapper-gtk", "UmountSnapshot {n}: {e}");
        }
    }
}

/// Runs `read` (in a thread) with the snapshots mounted only meanwhile. It fails if they are not those
/// `shown` anymore, also if they were replaced while reading.
pub(crate) async fn with_snapshots<T: Send + 'static>(
    proxy: &SnapperProxy<'static>,
    cfg: &str,
    shown: &snapper::Shown,
    numbers: &[u32],
    read: impl FnOnce() -> T + Send + 'static,
) -> zbus::Result<T> {
    let mounted = if shown.lvm { mount_for_read(proxy, cfg, shown, numbers).await? } else { Vec::new() };
    let out = gio::spawn_blocking(read).await;
    release(proxy, cfg, mounted).await;
    shown.only(numbers)?.check(proxy, cfg).await?;
    out.map_err(|_| zbus::Error::Failure("the read failed".into()))
}
