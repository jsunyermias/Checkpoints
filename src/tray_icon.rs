//! The icon itself. With StatusNotifierItem, as KDE Plasma and the recent versions of XFCE, and
//! otherwise in the tray of X11 (LXDE and older ones).
use super::toggle;
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::{Arc, OnceLock};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// The tray of X11 is not used while the desktop has the icon in the other way.
static NOTIFIER: AtomicBool = AtomicBool::new(false);
/// A window of ours that gets what the rest of the program tells to its thread.
static ICON: AtomicU32 = AtomicU32::new(0);
static X11: OnceLock<Option<(Arc<RustConnection>, usize)>> = OnceLock::new();

fn x11() -> Option<&'static (Arc<RustConnection>, usize)> {
    X11.get_or_init(|| RustConnection::connect(None).ok().map(|(conn, screen)| (Arc::new(conn), screen))).as_ref()
}

/// The image in the sizes of the trays, each with its bytes of red, green, blue and alpha.
fn images() -> HashMap<u16, Vec<u8>> {
    let Some(file) = file() else { return HashMap::new() };
    let image = |size: i32| -> Option<Vec<u8>> {
        let pixbuf = gtk::gdk_pixbuf::Pixbuf::from_file_at_size(&file, size, size).ok()?;
        let pixbuf = if pixbuf.has_alpha() { pixbuf } else { pixbuf.add_alpha(false, 0, 0, 0).ok()? };
        if (pixbuf.width(), pixbuf.height()) != (size, size) {
            return None;
        }
        let (stride, bytes) = (pixbuf.rowstride() as usize, pixbuf.read_pixel_bytes());
        Some((0..size as usize).flat_map(|y| bytes[y * stride..][..size as usize * 4].to_vec()).collect())
    };
    (16..=64).filter_map(|size| Some((size as u16, image(size)?))).collect()
}

/// As StatusNotifierItem wants them: alpha first.
fn pixmaps(images: &HashMap<u16, Vec<u8>>) -> Vec<Pixmap> {
    [16, 22, 24, 32, 48, 64].iter().filter_map(|size| {
        let bytes = images.get(size)?.as_chunks::<4>().0.iter().flat_map(|p| [p[3], p[0], p[1], p[2]]).collect();
        Some((i32::from(*size), i32::from(*size), bytes))
    }).collect()
}

pub fn start() {
    let icons = images();
    let item = Item { pixmaps: pixmaps(&icons) };
    glib::spawn_future_local(async {
        if let Err(e) = notifier(item).await {
            glib::g_warning!("snapper-gtk", "StatusNotifierItem: {e}");
        }
    });
    if icons.is_empty() {
        return;
    }
    // Panels start at the same time: the one with the other way has some time to say so
    glib::timeout_add_seconds_local_once(2, move || {
        std::thread::spawn(move || {
            let Some((conn, screen)) = x11() else { return };
            if let Err(e) = tray(conn, *screen, &icons) {
                glib::g_warning!("snapper-gtk", "System tray: {e}");
            }
        });
    });
}

/// The image of the icon of the application.
fn file() -> Option<std::path::PathBuf> {
    let display = gdk::Display::default()?;
    gtk::IconTheme::for_display(&display)
        .lookup_icon(crate::APP_ID, &[], 64, 1, gtk::TextDirection::None, gtk::IconLookupFlags::empty()).file()?.path()
}

// ── StatusNotifierItem ──────────────────────────────────────────

type Pixmap = (i32, i32, Vec<u8>);

struct Item {
    pixmaps: Vec<Pixmap>,
}

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    #[zbus(property)]
    fn category(&self) -> &str { "ApplicationStatus" }
    #[zbus(property)]
    fn id(&self) -> &str { crate::APP_ID }
    #[zbus(property)]
    fn title(&self) -> &str { crate::app_name() }
    #[zbus(property)]
    fn status(&self) -> &str { "Active" }
    #[zbus(property)]
    fn window_id(&self) -> i32 { 0 }
    /// The name only if the image could not be read: where it is not found by its name nothing is seen
    #[zbus(property)]
    fn icon_name(&self) -> &str { if self.pixmaps.is_empty() { crate::APP_ID } else { "" } }
    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<Pixmap> { self.pixmaps.clone() }
    #[zbus(property)]
    fn item_is_menu(&self) -> bool { false }
    #[zbus(property)]
    fn tool_tip(&self) -> (String, Vec<Pixmap>, String, String) {
        (String::new(), Vec::new(), crate::app_name().into(), String::new())
    }

    fn activate(&self, x: i32, y: i32) { toggle(x, y) }
    fn secondary_activate(&self, x: i32, y: i32) { toggle(x, y) }
    fn context_menu(&self, x: i32, y: i32) { toggle(x, y) }
    fn scroll(&self, _delta: i32, _orientation: &str) {}
}

#[zbus::proxy(
    interface = "org.kde.StatusNotifierWatcher",
    default_service = "org.kde.StatusNotifierWatcher",
    default_path = "/StatusNotifierWatcher",
    gen_blocking = false
)]
trait Watcher {
    fn register_status_notifier_item(&self, service: &str) -> zbus::Result<()>;
}

/// Registers it each time the panel of the desktop starts.
async fn notifier(item: Item) -> zbus::Result<()> {
    use futures_util::StreamExt;
    let conn = zbus::connection::Builder::session()?.serve_at("/StatusNotifierItem", item)?.build().await?;
    let name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
    conn.request_name(name.as_str()).await?;
    let bus = zbus::fdo::DBusProxy::new(&conn).await?;
    let watcher = WatcherProxy::new(&conn).await?;
    let mut changes = bus.receive_name_owner_changed_with_args(&[(0, "org.kde.StatusNotifierWatcher")]).await?;
    loop {
        set_notifier(watcher.register_status_notifier_item(&name).await.is_ok());
        if changes.next().await.is_none() {
            return Ok(());
        }
    }
}

fn set_notifier(on: bool) {
    NOTIFIER.store(on, SeqCst);
    // Its thread waits for events of X11
    let window = ICON.load(SeqCst);
    if let Some((conn, _)) = x11().filter(|_| window != 0) {
        let _ = conn.send_event(false, window, EventMask::NO_EVENT, ClientMessageEvent::new(32, window, AtomEnum::NONE, [0u32; 5]));
        let _ = conn.flush();
    }
}

// ── The tray of X11 ─────────────────────────────────────────────

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        MANAGER,
        _NET_SYSTEM_TRAY_OPCODE,
        _NET_SYSTEM_TRAY_VISUAL,
        _XEMBED_INFO,
        _NET_WM_NAME,
        UTF8_STRING,
    }
}

type X11Result<T> = Result<T, Box<dyn std::error::Error>>;

/// The size of the tray in which each panel leaves its icons.
struct Icon {
    window: Window,
    depth: u8,
    size: (u16, u16),
}

fn tray(conn: &RustConnection, screen: usize, icons: &HashMap<u16, Vec<u8>>) -> X11Result<()> {
    let root = &conn.setup().roots[screen];
    let atoms = Atoms::new(conn)?.reply()?;
    let selection = conn.intern_atom(false, format!("_NET_SYSTEM_TRAY_S{screen}").as_bytes())?.reply()?.atom;
    // A new tray says so in the root window. This one only gets what is said from here
    conn.change_window_attributes(root.root, &ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY))?;
    let own = conn.generate_id()?;
    conn.create_window(0, own, root.root, -1, -1, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &CreateWindowAux::new())?;
    ICON.store(own, SeqCst);
    let mut icon: Option<Icon> = None;
    loop {
        let owner = conn.get_selection_owner(selection)?.reply()?.owner;
        match &icon {
            Some(old) if NOTIFIER.load(SeqCst) => {
                conn.destroy_window(old.window)?;
                icon = None;
            }
            None if owner != 0 && !NOTIFIER.load(SeqCst) => icon = dock(conn, root, &atoms, owner).ok(),
            _ => {}
        }
        conn.flush()?;
        // Until something may have changed that
        loop {
            match conn.wait_for_event()? {
                Event::ClientMessage(e) if e.window == own || e.type_ == atoms.MANAGER => break,
                // The panel ended: its tray, and what was in it, with it
                Event::DestroyNotify(e) if icon.as_ref().is_some_and(|i| i.window == e.window) => {
                    icon = None;
                    break;
                }
                Event::ReparentNotify(e) if e.parent == root.root && icon.as_ref().is_some_and(|i| i.window == e.window) => {
                    conn.destroy_window(e.window)?;
                    icon = None;
                    break;
                }
                Event::ConfigureNotify(e) => {
                    if let Some(icon) = icon.as_mut().filter(|i| i.window == e.window) {
                        icon.size = (e.width, e.height);
                        // Everything is drawn again
                        conn.clear_area(true, icon.window, 0, 0, 0, 0)?;
                        conn.flush()?;
                    }
                }
                Event::Expose(e) if e.count == 0 => {
                    if let Some(icon) = icon.as_ref().filter(|i| i.window == e.window) {
                        // It may have gone meanwhile
                        let _ = draw(conn, icon, icons);
                    }
                }
                Event::ButtonPress(e) if (1..=3).contains(&e.detail) => toggle(e.root_x.into(), e.root_y.into()),
                _ => {}
            }
        }
    }
}

fn dock(conn: &RustConnection, root: &Screen, atoms: &Atoms, owner: Window) -> X11Result<Icon> {
    // With transparency if the tray has it
    let visual = conn.get_property(false, owner, atoms._NET_SYSTEM_TRAY_VISUAL, AtomEnum::VISUALID, 0, 1)?.reply()?
        .value32().and_then(|mut v| v.next()).unwrap_or(root.root_visual);
    let depth = root.allowed_depths.iter().find(|d| d.visuals.iter().any(|v| v.visual_id == visual)).map_or(root.root_depth, |d| d.depth);
    let events = EventMask::EXPOSURE | EventMask::STRUCTURE_NOTIFY | EventMask::BUTTON_PRESS;
    let window = conn.generate_id()?;
    let mut aux = CreateWindowAux::new().event_mask(events);
    if depth == root.root_depth && visual == root.root_visual {
        aux = aux.background_pixmap(1u32); // that of its parent
    } else {
        let colormap = conn.generate_id()?;
        conn.create_colormap(ColormapAlloc::NONE, colormap, root.root, visual)?;
        aux = aux.background_pixel(0).border_pixel(0).colormap(colormap);
    }
    conn.create_window(depth, window, root.root, 0, 0, 24, 24, 0, WindowClass::INPUT_OUTPUT, visual, &aux)?.check()?;
    conn.change_property8(PropMode::REPLACE, window, AtomEnum::WM_CLASS, AtomEnum::STRING, b"snapper-gtk\0snapper-gtk\0")?;
    conn.change_property8(PropMode::REPLACE, window, atoms._NET_WM_NAME, atoms.UTF8_STRING, crate::app_name().as_bytes())?;
    // Version 0, and to be seen
    conn.change_property32(PropMode::REPLACE, window, atoms._XEMBED_INFO, atoms._XEMBED_INFO, &[0, 1])?;
    let request = ClientMessageEvent::new(32, owner, atoms._NET_SYSTEM_TRAY_OPCODE, [x11rb::CURRENT_TIME, 0, window, 0, 0]);
    conn.send_event(false, owner, EventMask::NO_EVENT, request)?.check()?;
    Ok(Icon { window, depth, size: (24, 24) })
}

fn draw(conn: &RustConnection, icon: &Icon, icons: &HashMap<u16, Vec<u8>>) -> X11Result<()> {
    let (width, height) = icon.size;
    let size = width.min(height).min(64);
    let Some(pixels) = icons.get(&size.max(16)).filter(|_| size >= 16) else { return Ok(()) };
    let (x, y) = (((width - size) / 2) as i16, ((height - size) / 2) as i16);
    // Over what the panel has below
    let mut image = if icon.depth == 32 {
        vec![0; usize::from(size) * usize::from(size) * 4]
    } else {
        conn.get_image(ImageFormat::Z_PIXMAP, icon.window, x, y, size, size, !0)?.reply()?.data
    };
    let little = conn.setup().image_byte_order == ImageOrder::LSB_FIRST;
    if image.len() != pixels.len() {
        return Ok(()); // a screen without 32 bits for each pixel
    }
    for (under, over) in image.as_chunks_mut::<4>().0.iter_mut().zip(pixels.as_chunks::<4>().0) {
        let alpha = u32::from(over[3]);
        for (at, value) in [2, 1, 0].into_iter().zip(&over[..3]) {
            let at = if little { at } else { 3 - at };
            under[at] = ((u32::from(*value) * alpha + u32::from(under[at]) * (255 - alpha)) / 255) as u8;
        }
        let at = if little { 3 } else { 0 };
        under[at] = alpha as u8;
    }
    let gc = conn.generate_id()?;
    conn.create_gc(gc, icon.window, &CreateGCAux::new())?;
    conn.put_image(ImageFormat::Z_PIXMAP, icon.window, gc, size, size, x, y, 0, icon.depth, &image)?;
    conn.free_gc(gc)?;
    conn.flush()?;
    Ok(())
}

// ── Where the panel goes ────────────────────────────────────────

/// The part without bars of the screen where that point is, in pixels of X11.
pub fn work_area(x: i32, y: i32) -> Option<(i32, i32, i32, i32)> {
    let display = gdk::Display::default()?;
    let monitors: Vec<gdk::Monitor> = display.monitors().iter().filter_map(Result::ok).collect();
    let pixels = |m: &gdk::Monitor| {
        let (g, scale) = (m.geometry(), m.scale_factor());
        gdk::Rectangle::new(g.x() * scale, g.y() * scale, g.width() * scale, g.height() * scale)
    };
    let screens: Vec<gdk::Rectangle> = monitors.iter().map(pixels).collect();
    let here = *screens.iter().find(|r| r.contains_point(x, y)).or(screens.first())?;
    let all = net_work_area().map(|(x, y, w, h)| gdk::Rectangle::new(x, y, w, h)).and_then(|area| area.intersect(&here)).unwrap_or(here);
    Some((all.x(), all.y(), all.width(), all.height()))
}

fn net_work_area() -> Option<(i32, i32, i32, i32)> {
    let (conn, screen) = x11()?;
    let root = conn.setup().roots.get(*screen)?.root;
    let atom = conn.intern_atom(true, b"_NET_WORKAREA").ok()?.reply().ok()?.atom;
    if atom == 0 {
        return None;
    }
    let values: Vec<u32> = conn.get_property(false, root, atom, AtomEnum::CARDINAL, 0, 4).ok()?.reply().ok()?.value32()?.collect();
    let &[x, y, w, h] = values.as_slice() else { return None };
    (w > 0 && h > 0).then_some((x as i32, y as i32, w as i32, h as i32))
}

/// The identifier of the window in X11. GTK may be built without it, so it is looked for now
/// instead of when the program starts.
fn identifier(surface: &gdk::Surface) -> Option<Window> {
    use std::ffi::{c_char, c_ulong, c_void};
    extern "C" {
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }
    if surface.type_().name() != "GdkX11Toplevel" {
        return None;
    }
    // SAFETY: a null handle looks in the libraries of the program, and this is the declaration of the
    // function of GTK, which gets a surface of that type
    unsafe {
        let function = dlsym(std::ptr::null_mut(), c"gdk_x11_surface_get_xid".as_ptr());
        if function.is_null() {
            return None;
        }
        let function: extern "C" fn(*mut c_void) -> c_ulong = std::mem::transmute(function);
        Some(function(surface.as_ptr().cast()) as Window)
    }
}

/// Moves the window and gives it the keyboard, so that it closes when something else is used.
/// It has to be repeated until it says that it was already there.
pub fn move_to(surface: &gdk::Surface, (x, y): (i32, i32)) -> bool {
    let (Some((conn, screen)), Some(window)) = (x11(), identifier(surface)) else { return true };
    let moved = || -> X11Result<bool> {
        let root = conn.setup().roots[*screen].root;
        let atom = |name: &str| -> X11Result<Atom> { Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom) };
        let tell = |kind: Atom, data: [u32; 5]| -> X11Result<()> {
            let message = ClientMessageEvent::new(32, window, kind, data);
            conn.send_event(false, root, EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT, message)?;
            Ok(())
        };
        let (state, active) = (atom("_NET_WM_STATE")?, atom("_NET_ACTIVE_WINDOW")?);
        let wanted = [atom("_NET_WM_STATE_SKIP_TASKBAR")?, atom("_NET_WM_STATE_SKIP_PAGER")?, atom("_NET_WM_STATE_ABOVE")?];
        let has: Vec<u32> = conn.get_property(false, window, state, AtomEnum::ATOM, 0, 32)?.reply()?.value32().map(Iterator::collect).unwrap_or_default();
        let at = conn.translate_coordinates(window, root, 0, 0)?.reply()?;
        // The desktop may leave it a little further from its bar
        let there = (i32::from(at.dst_x) - x).abs() <= 48 && (i32::from(at.dst_y) - y).abs() <= 48;
        if !there {
            conn.configure_window(window, &ConfigureWindowAux::new().x(x).y(y))?;
        }
        for name in wanted {
            if !has.contains(&name) {
                tell(state, [1, name, 0, 2, 0])?;
            }
        }
        if !surface.downcast_ref::<gdk::Toplevel>().is_some_and(|t| t.state().contains(gdk::ToplevelState::FOCUSED)) {
            tell(active, [2, x11rb::CURRENT_TIME, 0, 0, 0])?;
        }
        conn.flush()?;
        // Not all window managers have those states
        Ok(there && has.contains(&wanted[0]))
    };
    moved().unwrap_or_else(|e| {
        glib::g_debug!("snapper-gtk", "Panel: {e}");
        true
    })
}
