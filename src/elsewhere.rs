//! Restores items of a snapshot to a folder chosen by the user.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::rc::Rc;

use gtk::gio;
use gtk::prelude::*;

use crate::changes;
use crate::copying::*;
use crate::i18n::tr;
use crate::window::Ui;

/// What to restore: snapshot `number` of a configuration, and where it is.
pub(crate) struct Source {
    pub(crate) config: String,
    pub(crate) number: u32,
    /// When it was taken: Snapper may give its number to another
    pub(crate) shown: crate::snapper::Shown,
    pub(crate) base: String,
    /// LVM: only mounted while it is read
    pub(crate) separate: bool,
}

/// Asks for a folder and restores `paths` (canonical forms) to it, inside the last folder that
/// contains them all.
pub(crate) async fn restore(ui: &Rc<Ui>, source: Source, mut paths: Vec<String>) {
    let title = tr("Restore to another folder…").trim_end_matches('…');
    let chooser = gtk::FileDialog::builder().title(title).modal(true).build();
    // Dismissed, or not in this computer
    let Some(place) = chooser.select_folder_future(Some(&ui.window)).await.ok().and_then(|f| f.path()) else { return };
    // Meanwhile the snapshot is not deleted from here
    let Some(_lock) = crate::window::lock_config(ui, &source.config) else { return };
    let (proxy, _held) = match crate::snapper::hold(&source.config).await {
        Ok(held) => held,
        Err(e) => return ui.toast(&e),
    };
    let shown = source.shown.only(&[source.number]);
    let same = async { shown.as_ref().map_err(|e| e.clone())?.check(&proxy, &source.config).await };
    if let Err(e) = same.await {
        return ui.toast(&crate::snapper::describe_error(&e));
    }
    let op = ui.ops.start(title);

    let mounted = match ui.proxy().filter(|_| source.separate) {
        Some(proxy) => match crate::mounting::mount_for_read(&proxy, &source.config, &source.shown, &[source.number]).await {
            Ok(mounted) => Some((proxy, mounted)),
            Err(e) => return op.failed(&crate::snapper::describe_error(&e)),
        },
        None => None,
    };

    // Each folder before what it contains
    paths.sort();
    let shared = common(&paths).to_owned();
    let name = changes::unescape(shared.rsplit('/').next().unwrap_or_default());
    let name = if name.is_empty() { source.config.clone().into_bytes() } else { name };
    let name = OsStr::from_bytes(&name);
    // A folder for several is taken from the start: nobody else can put or change anything in it.
    // What is alone is created by its own copy, which fails if something has that name by then.
    let alone = paths.len() == 1;
    let top = if alone { Ok(free(&place, name)) } else { reserve(&place, name) };
    let top = match top {
        Ok(top) => top,
        Err(e) => {
            if let Some((proxy, mounted)) = mounted {
                crate::mounting::release(&proxy, &source.config, mounted).await;
            }
            return op.failed(&e.to_string());
        }
    };
    let make = if alone { folder } else { inner_folder };

    let total = paths.len() as u32;
    let (mut done, mut problems, mut folders) = (0, Vec::new(), Vec::new());
    for (index, path) in paths.iter().enumerate() {
        op.progress(index as u32, total, &changes::display(path));
        let from = changes::join(&source.base, path);
        let to = if path.len() == shared.len() { top.clone() } else { top.join(OsStr::from_bytes(&changes::unescape(&path[shared.len() + 1..]))) };
        let copied = {
            let (from, to) = (from.clone(), to.clone());
            gio::spawn_blocking(move || {
                if let Some(parent) = to.parent().filter(|_| !alone) {
                    inner_folder(parent)?;
                }
                copy(&from, &to, make)
            }).await.unwrap_or_else(|_| Err(Failure::Other(tr("Could not read the snapshot").into())))
        };
        let copied = match copied {
            Err(Failure::Unreadable) => fetch(&from, &to, make).await,
            Err(Failure::Other(e)) => Err(e),
            Ok(copied) => Ok(copied),
        };
        match copied {
            Ok(copied) => {
                done += 1;
                folders.extend(copied.folder.map(|a| (to, a)));
                problems.extend(copied.incomplete.map(|e| format!("{}: {e}", changes::display(path))));
            }
            // Without authorization nothing else would be read either
            Err(e) if e == crate::privileged::AUTH_CANCELLED || e == crate::privileged::NOT_AUTHORIZED => {
                problems.push(crate::privileged::display_error(&e).to_owned());
                break;
            }
            Err(e) => problems.push(format!("{}: {}", changes::display(path), crate::privileged::display_error(&e))),
        }
    }
    problems.extend(finish_folders(folders));
    if let Some((proxy, mounted)) = mounted {
        crate::mounting::release(&proxy, &source.config, mounted).await;
    }

    let top = top.display();
    if problems.is_empty() {
        op.done(&format!("{}: {top}", crate::trf!("{done} items restored", done = done)));
    } else if done > 0 {
        op.warning(&format!("{}: {top}", crate::trf!("{done} items restored, with warnings", done = done)), &problems.join("\n"));
    } else {
        op.failed(&problems.join("\n"));
    }
}
