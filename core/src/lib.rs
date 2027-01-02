//! Checkpoints without its interface: what it asks Snapper, systemd and the administrator helper,
//! what it makes of the answers, and the panel of the system tray, which is drawn by another program.
//! It does not depend on GTK, only on GLib and GIO.

pub mod admin;
pub mod attributes;
pub mod changelog;
pub mod changes;
pub mod comparison;
pub mod copying;
pub mod demo;
pub mod edit;
pub mod folders;
pub mod i18n;
pub mod listing;
pub mod mounting;
pub mod packages;
pub mod preferences;
pub mod privileged;
pub mod snapper;
pub mod systemd;
pub mod tally;
pub mod tray;
pub mod values;

/// The program and the folder of its settings.
pub const NAME: &str = "snapper-gtk";

pub fn app_name() -> &'static str {
    i18n::tr("Checkpoints")
}

pub const APP_ID: &str = "io.github.jsunyermias.Checkpoints";

/// Where the packages install the administrator helper and the translations.
/// Set when building (`make`); without them, the development layout in /usr/local.
pub const LIBEXECDIR: &str = match option_env!("LIBEXECDIR") { Some(d) => d, None => "/usr/local/libexec" };
pub const LOCALEDIR: &str = match option_env!("LOCALEDIR") { Some(d) => d, None => "/usr/local/share/locale" };

/// The administrator helper, run through pkexec.
pub fn helper_path() -> String {
    // The preview has its own, so as not to touch that of the installed application
    format!("{LIBEXECDIR}/checkpoints-admin{}", if preview() { "-devel" } else { "" })
}

/// `make preview`: it does not mix with the installed application, nor use its helper.
pub fn preview() -> bool {
    cfg!(debug_assertions) && std::env::var_os("CHECKPOINTS_PREVIEW").is_some()
}

/// This same program. After an update the one that was running is no longer there.
pub fn program() -> std::io::Result<std::path::PathBuf> {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let path = std::env::current_exe()?;
    Ok(match path.as_os_str().as_bytes().strip_suffix(b" (deleted)") {
        Some(name) if !path.exists() => std::ffi::OsString::from_vec(name.to_vec()).into(),
        _ => path,
    })
}

/// This same program with other options.
pub fn spawn(options: &[&str]) -> Result<gio::Subprocess, glib::Error> {
    let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::NONE);
    let program = program().map_err(|e| glib::Error::new(gio::IOErrorEnum::Failed, &e.to_string()))?;
    let mut argv = vec![program.as_os_str()];
    argv.extend(options.iter().map(std::ffi::OsStr::new));
    launcher.spawn(&argv)
}
