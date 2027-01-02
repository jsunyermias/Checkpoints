//! What the application remembers for its next start, which its panel of the system tray also reads.

use std::collections::BTreeSet;
use std::path::PathBuf;

fn file(name: &str) -> PathBuf {
    glib::user_config_dir().join(crate::NAME).join(name)
}

/// The size of the window.
pub fn window_file() -> PathBuf {
    file("window.ini")
}

pub fn appearance_file() -> PathBuf {
    file("appearance")
}

/// `system`, `light` or `dark`.
pub fn appearance() -> String {
    known_appearance(&std::fs::read_to_string(appearance_file()).unwrap_or_default()).to_owned()
}

fn known_appearance(text: &str) -> &str {
    Some(text.trim()).filter(|id| ["light", "dark"].contains(id)).unwrap_or("system")
}

fn hidden_file() -> PathBuf {
    file("sidebar.ini")
}

/// The hidden configurations and whether to show them anyway.
pub fn load_hidden() -> (BTreeSet<String>, bool) {
    let kf = glib::KeyFile::new();
    if crate::demo::is_on() || kf.load_from_file(hidden_file(), glib::KeyFileFlags::NONE).is_err() {
        return Default::default();
    }
    let names = kf.keys("hidden").map(|keys| {
        keys.iter().filter_map(|k| kf.string("hidden", k.as_str()).ok()).map(String::from).collect()
    }).unwrap_or_default();
    (names, kf.boolean("sidebar", "show-hidden").unwrap_or(false))
}

pub fn save_hidden(hidden: &BTreeSet<String>, show: bool) -> Result<(), glib::Error> {
    if crate::demo::is_on() {
        return Ok(()); // it only has the names of the example
    }
    let kf = glib::KeyFile::new();
    for (i, name) in hidden.iter().enumerate() {
        kf.set_string("hidden", &i.to_string(), name);
    }
    kf.set_boolean("sidebar", "show-hidden", show);
    let path = hidden_file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    kf.save_to_file(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_appearances_that_exist() {
        assert_eq!(["dark\n", " light ", "system", "", "blue"].map(known_appearance), ["dark", "light", "system", "system", "system"]);
    }
}
