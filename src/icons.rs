//! The symbolic icons that the theme of the desktop may not have (see data/fallback-icons).
use gtk::{gdk, gio, glib};

static ICONS: &[u8] = include_bytes!("../data/fallback-icons.gresource");
const PATH: &str = "/io/github/jsunyermias/Checkpoints/icons";

fn resource() -> Result<gio::Resource, glib::Error> {
    gio::Resource::from_data(&glib::Bytes::from_static(ICONS))
}

pub fn install(display: &gdk::Display) {
    let theme = gtk::IconTheme::for_display(display);
    match resource() {
        Ok(resource) => {
            gio::resources_register(&resource);
            theme.add_resource_path(PATH);
        }
        Err(e) => glib::g_warning!("snapper-gtk", "Icons: {e}"),
    }
    #[cfg(debug_assertions)]
    theme.add_search_path(concat!(env!("CARGO_MANIFEST_DIR"), "/data/icons"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn none_of_those_used_is_missing() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let inside = resource().unwrap().enumerate_children(PATH, gio::ResourceLookupFlags::NONE).unwrap();
        let mut files: Vec<String> = std::fs::read_dir(root.join("data/fallback-icons")).unwrap()
            .map(|f| f.unwrap().file_name().into_string().unwrap()).filter(|f| f.ends_with(".svg")).collect();
        files.sort();
        let mut names: Vec<String> = inside.iter().map(ToString::to_string).collect();
        names.sort();
        assert_eq!(names, files, "run tools/build-icons.py");
        for file in std::fs::read_dir(root.join("src")).unwrap() {
            let text = std::fs::read_to_string(file.unwrap().path()).unwrap();
            for icon in text.split('"').filter(|s| s.len() > 9 && s.ends_with("-symbolic") && !s.contains(char::is_whitespace)) {
                assert!(names.contains(&format!("{icon}.svg")), "{icon}");
            }
        }
    }
}
