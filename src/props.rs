//! Properties of a file or folder in the two compared versions.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use crate::admin::unhex;

use crate::browser::Browser;
use crate::changes;
use crate::snapper;
use crate::window::{info_row, Ui};

// ── Properties of a file or folder in both versions ───────

#[derive(Clone, PartialEq)]
struct Props {
    kind: String,
    size: u64,
    /// Permissions (without the type bits)
    mode: u32,
    uid: u32,
    gid: u32,
    mtime: i64,
    target: Option<String>,
}

enum Lookup {
    Found(Props),
    Missing,
    Denied,
}

async fn props_admin(paths: [Option<std::path::PathBuf>; 2]) -> Result<[Lookup; 2], String> {
    let args = paths.map(|p| p.unwrap_or_default().into_os_string());
    let mut response = String::new();
    crate::admin::request("props", &args, |line| {
        response.push_str(&String::from_utf8_lossy(line));
        response.push('\n');
    }).await?;
    Ok(parse_admin(&response))
}

/// Extended attributes of a version: name and value.
type Attributes = std::collections::BTreeMap<String, Vec<u8>>;

/// None if that version does not have the item. An error is not the same as not having any.
async fn attributes(path: &Option<std::path::PathBuf>, item: &Lookup) -> Result<Attributes, String> {
    let mut out = Attributes::new();
    let (Some(path), Lookup::Found(_)) = (path, item) else { return Ok(out) };
    crate::admin::request("xattrs", &[path], |line| {
        if let Some(end) = line.iter().position(|b| *b == 0) {
            out.insert(String::from_utf8_lossy(&line[..end]).into_owned(), line[end + 1..].to_vec());
        }
    }).await?;
    Ok(out)
}

/// Text if it is text (they usually end in NUL); otherwise its bytes.
fn attribute_value(value: &[u8]) -> String {
    let text = value.strip_suffix(b"\0").unwrap_or(value);
    match std::str::from_utf8(text) {
        Ok(t) if !t.chars().any(char::is_control) => t.to_owned(),
        _ => {
            let hex: String = value.iter().take(32).map(|b| format!("{b:02x}")).collect();
            if value.len() > 32 { format!("0x{hex}…") } else { format!("0x{hex}") }
        }
    }
}

/// The attributes of both versions; nothing if there are none. If those of one could not be read,
/// they are not compared: it is said why.
fn attributes_group(both: &[Result<Attributes, String>; 2], old_label: &str, new_label: &str) -> Option<adw::PreferencesGroup> {
    let group = adw::PreferencesGroup::builder().title(crate::i18n::tr("Extended attributes")).build();
    let (old, new) = match both {
        [Ok(old), Ok(new)] if old.is_empty() && new.is_empty() => return None,
        [Ok(old), Ok(new)] => (old, new),
        _ => {
            for (label, of) in [(old_label, &both[0]), (new_label, &both[1])] {
                if let Err(e) = of {
                    add_property(&group, label, crate::privileged::display_error(e), false);
                }
            }
            return Some(group);
        }
    };
    let names: std::collections::BTreeSet<&String> = old.keys().chain(new.keys()).collect();
    for name in names {
        let (o, n) = (old.get(name), new.get(name));
        let show = |v: Option<&Vec<u8>>| v.map_or_else(|| "—".to_string(), |v| attribute_value(v));
        if o == n {
            add_property(&group, name, &show(o), false);
        } else {
            add_property(&group, name, &format!("{old_label}: {}\n{new_label}: {}", show(o), show(n)), true);
        }
    }
    Some(group)
}

/// Adds how much of the contents changed, if both versions are files with something in them.
fn add_contents(
    group: &adw::PreferencesGroup, old: &Lookup, new: &Lookup,
    paths: &[Option<std::path::PathBuf>; 2], mounts: Option<crate::content::Mounts>,
) {
    if let (Lookup::Found(o), Lookup::Found(n), [Some(a), Some(b)]) = (old, new, paths) {
        let file = |p: &Props| p.kind == crate::i18n::tr("File");
        if file(o) && file(n) && o.size.max(n.size) > 0 {
            crate::content::add_row(group, [a.clone(), b.clone()], o.size.max(n.size), mounts);
        }
    }
}

pub(crate) async fn explorer_properties(
    paths: [Option<std::path::PathBuf>; 2], label: &str, mounts: Option<crate::content::Mounts>,
) -> Result<adw::Dialog, String> {
    let [old, new] = props_admin(paths.clone()).await?;
    if matches!(old, Lookup::Denied) || matches!(new, Lookup::Denied) {
        return Err(crate::i18n::tr("Cannot read the snapshots.").to_owned());
    }
    let group = adw::PreferencesGroup::new();
    let current = crate::i18n::tr("Current system");
    fill_props(&group, &old, &new, label, current);
    let page = adw::PreferencesPage::new();
    page.add(&group);
    // The current system compared with itself says nothing
    if paths[0] != paths[1] {
        add_contents(&group, &old, &new, &paths, mounts);
    }
    if let Some(group) = attributes_group(&[attributes(&paths[0], &old).await, attributes(&paths[1], &new).await], label, current) {
        page.add(&group);
    }
    Ok(props_dialog(&adw::HeaderBar::new(), &page))
}

/// The panel over the window that shows the properties of a file.
fn props_dialog(header: &adw::HeaderBar, page: &adw::PreferencesPage) -> adw::Dialog {
    let view = adw::ToolbarView::new();
    view.add_top_bar(header);
    view.set_content(Some(page));
    adw::Dialog::builder()
        .title(crate::i18n::tr("Properties"))
        .content_width(460)
        .content_height(560)
        .child(&view)
        .build()
}

fn parse_admin(out: &str) -> [Lookup; 2] {
    let mut lines = out.lines();
    let mut parse = || -> Lookup {
        let Some(line) = lines.next() else { return Lookup::Denied };
        match line {
            "DENIED" => return Lookup::Denied,
            "MISSING" => return Lookup::Missing,
            _ => {}
        }
        let f: Vec<&str> = line.split('\t').collect();
        // The link line always goes last, even if this one cannot be parsed
        let link = lines.next();
        if f.len() != 6 {
            return Lookup::Denied;
        }
        let target = match link {
            Some("NOLINK") => None,
            Some(l) => match l.strip_prefix("LINK\t").and_then(unhex) {
                Some(bytes) => {
                    use std::os::unix::ffi::OsStringExt;
                    Some(std::ffi::OsString::from_vec(bytes).to_string_lossy().into_owned())
                }
                None => return Lookup::Denied,
            },
            None => return Lookup::Denied,
        };
        let kind = match f[0] {
            "directory" => crate::i18n::tr("Folder"),
            "symbolic link" => crate::i18n::tr("Symbolic link"),
            "regular file" | "regular empty file" => crate::i18n::tr("File"),
            "fifo" => crate::i18n::tr("Pipe (FIFO)"),
            "socket" => "Socket",
            k if k.contains("device") => crate::i18n::tr("Device"),
            _ => crate::i18n::tr("Other"),
        };
        let (Ok(size), Ok(mode), Ok(uid), Ok(gid), Ok(mtime)) =
            (f[1].parse(), u32::from_str_radix(f[2], 8), f[3].parse(), f[4].parse(), f[5].parse())
        else {
            return Lookup::Denied;
        };
        Lookup::Found(Props { kind: kind.into(), size, mode, uid, gid, mtime, target })
    };
    let first = parse();
    let second = parse();
    [first, second]
}

/// uid/gid → name, from the current system's /etc/passwd and /etc/group.
fn id_name(file: &str, id: u32) -> String {
    thread_local! {
        static CACHE: RefCell<HashMap<(String, u32), String>> = RefCell::new(HashMap::new());
    }
    CACHE.with(|c| {
        if let Some(n) = c.borrow().get(&(file.to_string(), id)) {
            return n.clone();
        }
        let name = std::fs::read_to_string(file)
            .ok()
            .and_then(|t| {
                t.lines().find_map(|l| {
                    let mut it = l.split(':');
                    let name = it.next()?;
                    let _ = it.next();
                    (it.next()?.parse::<u32>().ok()? == id).then(|| name.to_string())
                })
            })
            .map(|n| format!("{n} ({id})"))
            .unwrap_or_else(|| id.to_string());
        c.borrow_mut().insert((file.to_string(), id), name.clone());
        name
    })
}

fn mode_string(mode: u32) -> String {
    let mut s = String::new();
    for (i, c) in "rwxrwxrwx".chars().enumerate() {
        let bit = 0o400 >> i;
        let special = match i {
            2 if mode & 0o4000 != 0 => Some(if mode & bit != 0 { 's' } else { 'S' }),
            5 if mode & 0o2000 != 0 => Some(if mode & bit != 0 { 's' } else { 'S' }),
            8 if mode & 0o1000 != 0 => Some(if mode & bit != 0 { 't' } else { 'T' }),
            _ => None,
        };
        s.push(special.unwrap_or(if mode & bit != 0 { c } else { '-' }));
    }
    format!("{s} ({:o})", mode)
}

fn fmt_datetime(ts: i64) -> String {
    glib::DateTime::from_unix_local(ts)
        .ok()
        .and_then(|d| d.format("%e %b %Y, %H:%M:%S").ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

fn add_property(group: &adw::PreferencesGroup, title: &str, value: &str, changed: bool) {
    let row = adw::ActionRow::builder()
        .title(title)
        .subtitle(value)
        .use_markup(false)
        .subtitle_selectable(true)
        .css_classes(["property"])
        .build();
    if changed {
        mark_changed(&row);
    }
    group.add(&row);
}

pub(crate) fn mark_changed(row: &adw::ActionRow) {
    row.add_suffix(
        &gtk::Label::builder()
            .label(crate::i18n::tr("Changed"))
            .valign(gtk::Align::Center)
            .css_classes(["caption-heading", "warning"])
            .build(),
    );
}

fn fill_props(
    group: &adw::PreferencesGroup,
    old: &Lookup,
    new: &Lookup,
    old_label: &str,
    new_label: &str,
) {
    let add = |title: &str, value: String, changed: bool| add_property(group, title, &value, changed);

    type Get = fn(&Props) -> String;
    let fields: [(&str, Get); 7] = [
        (crate::i18n::tr("Type"), |p| p.kind.clone()),
        (crate::i18n::tr("Link to"), |p| p.target.clone().unwrap_or_default()),
        (crate::i18n::tr("Size"), |p| format!("{} ({} bytes)", glib::format_size(p.size), p.size)),
        (crate::i18n::tr("Permissions"), |p| mode_string(p.mode)),
        (crate::i18n::tr("Owner"), |p| id_name("/etc/passwd", p.uid)),
        (crate::i18n::tr("Group"), |p| id_name("/etc/group", p.gid)),
        (crate::i18n::tr("Last modified"), |p| fmt_datetime(p.mtime)),
    ];

    match (old, new) {
        (Lookup::Found(o), Lookup::Found(n)) => {
            for (title, get) in fields {
                let (vo, vn) = (get(o), get(n));
                if vo.is_empty() && vn.is_empty() {
                    continue;
                }
                if vo == vn {
                    add(title, vo, false);
                } else {
                    add(title, format!("{old_label}: {vo}\n{new_label}: {vn}"), true);
                }
            }
        }
        (Lookup::Found(p), Lookup::Missing) | (Lookup::Missing, Lookup::Found(p)) => {
            let only = if matches!(old, Lookup::Found(_)) { old_label } else { new_label };
            add(crate::i18n::tr("Exists in"), only.to_string(), false);
            for (title, get) in fields {
                let v = get(p);
                if !v.is_empty() {
                    add(title, v, false);
                }
            }
        }
        (Lookup::Missing, Lookup::Missing) => add(crate::i18n::tr("Status"), crate::i18n::tr("Does not exist in either version").into(), false),
        _ => {}
    }
}

/// `generation`: the comparison the item comes from (the list or the
/// changelog the user saw); restoring is only valid while it is still current.
pub(crate) fn open_props(ui: &Rc<Ui>, st: &Rc<RefCell<Browser>>, path: &str, status: Option<u32>, generation: u64) {
    let (paths, mounts) = {
        let s = st.borrow();
        let paths = [s.base_old.as_deref(), s.base_new.as_deref()].map(|base| base.map(|b| changes::join(b, path)));
        // LVM: the snapshots are mounted only while their properties are read
        (paths, Some((s.cfg.clone(), s.shown.clone(), [s.a, s.b])))
    };
    let origin = ui.content_nav.visible_page();
    let (ui, st, path) = (ui.clone(), st.clone(), path.to_owned());
    glib::spawn_future_local(async move {
        let still_here = || ui.content_nav.visible_page() == origin && st.borrow().generation == generation;
        let mounted = match (&mounts, ui.proxy()) {
            (Some((cfg, shown, numbers)), Some(proxy)) => match crate::browser::mount_for_read(&proxy, cfg, shown, numbers).await {
                Ok(numbers) => Some((proxy.clone(), numbers)),
                Err(e) if still_here() => return ui.toast(&crate::snapper::describe_error(&e)),
                Err(_) => return,
            },
            _ => None,
        };
        // The first query requires authorization even for readable files.
        let result = props_admin(paths.clone()).await;
        let extended = match &result {
            Ok([old, new]) => [attributes(&paths[0], old).await, attributes(&paths[1], new).await],
            Err(_) => [Ok(Attributes::new()), Ok(Attributes::new())],
        };
        if let (Some((proxy, numbers)), Some((cfg, ..))) = (mounted, &mounts) {
            crate::browser::release(&proxy, cfg, numbers).await;
        }
        // While the user was asked for the password, they may have been replaced
        if let (Some((cfg, shown, numbers)), Some(proxy)) = (&mounts, ui.proxy()) {
            let same = async { shown.only(numbers)?.check(&proxy, cfg).await };
            if let Err(e) = same.await {
                if still_here() {
                    ui.toast(&crate::snapper::describe_error(&e));
                }
                return;
            }
        }
        if !still_here() {
            return;
        }
        match result {
            Err(e) => ui.toast(crate::privileged::display_error(&e)),
            Ok([Lookup::Denied, _] | [_, Lookup::Denied]) => ui.toast(crate::i18n::tr("Cannot read the snapshots.")),
            Ok(values) => {
                let mounts = mounts.zip(ui.proxy()).map(|((config, shown, numbers), proxy)| {
                    crate::content::Mounts { proxy, config, shown: (*shown).clone(), numbers: numbers.to_vec() }
                });
                show_props(&ui, &st, &path, status, generation, values, Extra { paths, extended, mounts });
            }
        }
    });
}

/// What the properties show besides the usual fields.
struct Extra {
    paths: [Option<std::path::PathBuf>; 2],
    extended: [Result<Attributes, String>; 2],
    mounts: Option<crate::content::Mounts>,
}

fn show_props(ui: &Rc<Ui>, st: &Rc<RefCell<Browser>>, path: &str, status: Option<u32>, generation: u64, [old, new]: [Lookup; 2], extra: Extra) {
    let (cfg, a, b, on_restored) = {
        let s = st.borrow();
        (s.cfg.clone(), s.a, s.b, s.on_restored.clone())
    };
    let old_label = format!("#{a}");
    let new_label = if b == 0 { crate::i18n::tr("Current system").to_string() } else { format!("#{b}") };
    let shown = changes::display(path);
    let basename = if shown == "/" {
        "/".to_string()
    } else {
        shown.rsplit('/').next().unwrap_or(&shown).to_string()
    };

    let page_content = adw::PreferencesPage::new();

    let summary = adw::PreferencesGroup::new();
    summary.add(&info_row(crate::i18n::tr("Path"), &changes::display_marked(path)));
    summary.add(&info_row(
        crate::i18n::tr("Change"),
        &status
            .map(snapper::status_details)
            .unwrap_or_else(|| crate::i18n::tr("No changes to this item").into()),
    ));
    summary.add(&info_row(crate::i18n::tr("Comparison"), &format!("{old_label} → {new_label}")));
    // Snapper has already compared the contents: only if it found them different
    if status.is_some_and(|s| s & snapper::CONTENT != 0) {
        add_contents(&summary, &old, &new, &extra.paths, extra.mounts);
    }
    page_content.add(&summary);

    let props = adw::PreferencesGroup::builder().title(crate::i18n::tr("Properties")).build();
    page_content.add(&props);
    fill_props(&props, &old, &new, &old_label, &new_label);
    if let Some(group) = attributes_group(&extra.extended, &old_label, &new_label) {
        page_content.add(&group);
    }

    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&adw::WindowTitle::new(crate::i18n::tr("Properties"), &basename)));
    let dialog = props_dialog(&header, &page_content);
    if status.is_some() {
        let restore_btn = gtk::Button::builder()
            .icon_name("edit-undo-symbolic")
            .tooltip_text(crate::trf!("Restore as it was in {old_label}", old_label = old_label))
            .build();
        header.pack_end(&restore_btn);
        let (ui, cfg, path, st) = (ui.clone(), cfg.clone(), path.to_string(), st.clone());
        let panel = dialog.downgrade();
        restore_btn.connect_clicked(move |_| {
            // Same check as the other restores
            if let Err(msg) = st.borrow().can_restore(generation) {
                return ui.toast(msg);
            }
            let (ui, cfg, path, on_restored, st) = (ui.clone(), cfg.clone(), path.clone(), on_restored.clone(), st.clone());
            let panel = panel.clone();
            glib::spawn_future_local(async move {
                let body = crate::trf!("The current system in the {arg0} will be modified: {arg1} {arg2}.", arg0 = crate::browser::volume_label(&ui, &cfg), arg1 = changes::exact(&path), arg2 = if b == 0 {
                        crate::trf!("will return to its state in #{a}", a = a)
                    } else {
                        crate::trf!("will return to its state in #{a} (its changes between #{a} and #{b} will be undone)", a = a, b = b)
                    });
                let Some(shown) = st.borrow().tree().map(|t| t.shown.clone()) else { return };
                let body = body + &crate::browser::writable_note(&ui, &cfg, &shown).await;
                let dialog = adw::AlertDialog::new(Some(crate::i18n::tr("Restore?")), Some(&body));
                dialog.add_responses(&[("cancel", crate::i18n::tr("_Cancel")), ("restore", crate::i18n::tr("_Restore"))]);
                dialog.set_response_appearance("restore", adw::ResponseAppearance::Destructive);
                dialog.set_default_response(Some("cancel"));
                dialog.set_close_response("cancel");
                if dialog.choose_future(Some(&ui.window)).await != "restore" {
                    return;
                }
                // Revalidate: the comparison may have changed while the dialog was open
                if let Err(msg) = st.borrow().can_restore(generation) {
                    return ui.toast(msg);
                }
                // A single path: it goes in one call and snapper decides the order
                let result = crate::browser::restore_with_progress(&ui, &cfg, a, b, &shown, &[path], |_| false).await;
                if result == crate::browser::Restored::Done {
                    if let Some(panel) = panel.upgrade() {
                        panel.close();
                    }
                }
                if result.touched()
                    && b == 0 {
                        if let Some(f) = on_restored.and_then(|w| w.upgrade()) {
                            f();
                        }
                    }
            });
        });
    }

    dialog.present(Some(&ui.window));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real program (without pkexec), with a link whose target has
    /// line breaks (also at the end) and a file after it.
    #[test]
    fn link_targets_with_newlines() {
        let dir = std::env::temp_dir().join(format!("checkpoints-props-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let link = dir.join("enlace");
        let file = dir.join("file");
        std::os::unix::fs::symlink("a\nMISSING\nb\n", &link).unwrap();
        std::fs::write(&file, "1234").unwrap();
        let context = glib::MainContext::new();
        context.block_on(crate::admin::local(dir.to_str().unwrap()));
        let [l, f] = context.block_on(props_admin([Some(link.clone()), Some(file)])).unwrap();
        let [outside, traversal] = context.block_on(props_admin([Some("/etc/passwd".into()), Some(dir.join("../other"))])).unwrap();
        assert!(matches!((outside, traversal), (Lookup::Denied, Lookup::Denied)));
        let [missing, blocked] = context.block_on(props_admin([Some(dir.join("missing")), Some(link.join("file"))])).unwrap();
        assert!(matches!((missing, blocked), (Lookup::Missing, Lookup::Denied)));
        // Contents: through the same helper
        let other = dir.join("other-file");
        std::fs::write(&other, "1235").unwrap();
        let mut response = Vec::new();
        context.block_on(crate::admin::request("blocks", &[dir.join("file").as_os_str(), other.as_os_str(), "0".as_ref()],
            |line| response = line.to_vec())).unwrap();
        assert_eq!((&response[..16], &response[96..]), (&[4u64.to_le_bytes(), 1u64.to_le_bytes()].concat()[..], &[0b1000][..]));
        let Lookup::Found(l) = l else { panic!("the link could not be read") };
        assert_eq!(l.kind, "Symbolic link");
        assert_eq!(l.target.as_deref(), Some("a\nMISSING\nb\n"));
        // The second one has not been displaced
        let Lookup::Found(f) = f else { panic!("the file could not be read") };
        assert_eq!((f.kind.as_str(), f.size, f.target), ("File", 4, None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn attribute_values_are_text_or_bytes() {
        assert_eq!(attribute_value(b"system_u:object_r:etc_t:s0\0"), "system_u:object_r:etc_t:s0");
        assert_eq!(attribute_value(b"\x02\0\0\0"), "0x02000000");
        assert_eq!(attribute_value(&[255; 40]), format!("0x{}…", "ff".repeat(32)));
    }

    #[test]
    fn unreadable_output_is_not_zero() {
        // Fields that cannot be parsed: unreadable (not size 0, nor permissions 0)
        let [a, b] = parse_admin("regular file\tx\t644\t0\t0\t1\nNOLINK\nMISSING\n");
        assert!(matches!(a, Lookup::Denied));
        assert!(matches!(b, Lookup::Missing));
        let [a, _] = parse_admin("symbolic link\t3\t777\t0\t0\t1\nLINK\tzz\n");
        assert!(matches!(a, Lookup::Denied));
        assert_eq!(unhex("610a62"), Some(b"a\nb".to_vec()));
        assert_eq!(unhex("6"), None);
    }
}
