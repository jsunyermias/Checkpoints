# Checkpoints: detailed documentation

Principle: the app only shows and handles what snapper already does (its D-Bus API,
its commands and its systemd timers). It adds no features of its own and stores no
data of its own in snapper.

Graphical interface for [Snapper](http://snapper.io) written in Rust with GTK4 and
libadwaita. It talks directly to `snapperd` over D-Bus (`org.opensuse.Snapper`, system
bus), like the `snapper` command, so it does not need to run as root.

## Features

**Snapshots**
- Sidebar with the configurations: subvolume and number of snapshots, and three
  indicators (operation running, timeline snapshots enabled, and a padlock if your user
  has no permission).
- Pre/post pairs are grouped, as in `snapper list`.
- **Create** single, *pre* or *post* snapshots (closing an open *pre*), with any
  cleanup algorithm, the “important” mark, user data (`key=value, …`, like
  `--userdata`) and, for single ones, writable if wanted.
- **Properties**: a single dialog shows what cannot be changed (number, dates, user,
  type) and edits description, cleanup, “important”, user data and read-only
  (`snapper modify`). It opens from the snapshot page header and from the list's
  context menu. Snapshots can also be deleted.
- **Clean up now** by number, timeline or unchanged pre/post pairs (`snapper cleanup`),
  from the trash button beside the “Snapshots” heading.
- **Unmount** snapshots mounted separately (LVM): an eject button appears on the row of
  each mounted snapshot.
- **Thin-provisioned LVM** volumes (ext4 or xfs) work as well as Btrfs subvolumes.
  New Configuration accepts the volume's mount point. Snapper's own detection reports
  such a volume as plain ext4 or xfs and refuses it, so the application passes
  `--fstype lvm(ext4)` or `lvm(xfs)` when the path is on one of those filesystems. Like
  snapper's own commands, the browser only has the snapshots mounted while it reads
  them: when comparing it reads type and size of every changed item at once and keeps
  them, and the properties page or a folder with unchanged files mounts them just for
  that read (snapperd unmounts them shortly after). Opening in Files uses snapper's
  “mount”, which stays until “Unmount”. Rollback and the Space settings (Btrfs quotas) are only offered on Btrfs.
  On Fedora, SELinux only labels `.snapshots` for `/`, `/home` and `/var/home`; for a
  configuration elsewhere, label it first or snapperd cannot create snapshots there:
  `semanage fcontext -a -t snapperd_data_t '/srv/data/\.snapshots(/.*)?'` and
  `restorecon -R /srv/data`. `tools/test-vm.sh` builds a small VM with LVM thin volumes
  for testing.
- **Multiple selection** with a circle on the left of each snapshot, file or folder.
  As soon as something is selected, a bar appears at the bottom with select all and
  deselect; in the list, also cleanup and delete (a single snapper call); in the
  browser, restore (a folder contributes everything that changed inside it). The selection
  is kept when changing folders or searching.
- **Context menu** (right click or long press): on a snapshot, open, properties,
  delete and explore in Files;
  on a file or folder, view properties, restore, open in Files and copy the path.
- Each row shows its **cleanup algorithm** and a menu to change it: keep
  (no automatic cleanup), by number, timeline or unchanged pre/post pair.
- **Changes browser** in the style of Back In Time: folder tree with breadcrumbs,
  each entry marked as new, modified or deleted, and folders with the
  count of what changed inside. Alt+↑ goes up one folder.
- **Compare** the snapshot with the current system or with any other snapshot.
- Unchanged files are shown by default. They can be hidden from the snapshot's menu.
- **Filter** (new / modified / deleted).
- **Search** the changes (Ctrl+F) by path.
- **Changelog** groups the paths into added, modified and deleted.
  **Save changelog** exports all pages of the active filter as text. The list
  uses the already loaded comparison and does not include file contents.
- **Properties** of each file or folder in both versions: type, size, permissions,
  owner, group, date and link target, with the changes highlighted.
- **Restore** an item, the current folder or the search results (`snapper undochange`),
  with progress taken from snapper's verbose output (`-v`) and any warnings it gives.
- **Restore the whole snapshot**: undo all changes (`undochange` without paths)
  or, on “/”, go back to it with `snapper rollback` (a reboot is needed).
- When undoing the changes between two snapshots, each file that changed between them
  returns to its version in the first one even if it changed again afterwards: those later
  changes are lost. Other files are not touched. The dialog says so.
- Restores only use what is shown: if the comparison changes (or the list has not been
  updated yet), properties, changelog or selection opened with the previous one can no longer
  be used to restore, and the app says so.
- **Operations indicator** at the foot of the sidebar (without overflowing it; with the
  window collapsed, at the foot of the window): progress ring and title; clicking it expands
  the details and warnings of each operation.
- Open the snapshot in Files at the current folder.

**Configuration** (the settings button at the left of the header bar, or Ctrl+,)
- Timeline snapshots: enable, clean up and limits per hour/day/week/month/quarter/year.
- Cleanup by number (accepts `2-10` ranges), empty pre/post pairs, space limits.
- On Btrfs without quotas, “Set up” in the Space group does what `snapper setup-quota`
  does (snapperd's `SetupQuota`, allowed to the configuration's users). With quotas, each
  snapshot row shows the space only it uses (both, for a pre/post pair), like the
  “Used Space” column of `snapper list`.
- Access (`ALLOW_USERS`, `ALLOW_GROUPS`, `SYNC_ACL`) and advanced options.
- Create and delete configurations (main menu).
- All changes are applied together when the dialog closes.

**Automatic routines** (main menu)
- Enable/disable `snapper-timeline.timer`, `snapper-cleanup.timer` and `snapper-boot.timer`,
  with next and last run, and a button to run them now.
- Which configurations get timeline snapshots.

**General**
- Adaptive layout (the sidebar collapses below 600 sp) and remembered window size.
- Updates itself from snapperd signals.
- Shortcuts: Ctrl+N new, F5/Ctrl+R reload (the list already updates itself from snapper
  notifications), Ctrl+, settings, Ctrl+? shortcuts, Ctrl+W/Ctrl+Q close.
- F5 reads the configurations again: if they are the same, it updates the panel (snapshots,
  permissions, timeline) and the list of the open one without losing the selection; if they
  were created or deleted elsewhere, it rebuilds the panel.
- When saving a snapshot's properties, or changing its cleanup (one or several), only what was
  changed is saved; the rest is read again right before, in case it changed elsewhere. There is
  only one modification at a time per configuration, so that two never read the same data and
  overwrite each other.
- When enabling or disabling a routine, the app waits for systemd to finish (it queues the
  command) and checks the result (enabled and running, or disabled and stopped); the switch
  and the text always show the real state. If its state cannot be read, the app says so, and
  it is not confused with “not installed” or “stopped”. While systemd is starting or
  stopping it, or a command for that routine is running, the switch and “Run now” are
  locked.

## Privileges

The interface runs as the current user. When opening Settings, Routines, New Configuration
or a file's Properties, or when performing an operation that requires administrator permissions, Polkit
authorizes a private session. Checkpoints reuses that session until the application closes.
If the helper process ends earlier, authorization is requested again on the next access.
The app does not store the password or change Polkit rules. Restore and delete
confirmations are still required.

Operations allowed by snapperd still use D-Bus. The helper process accepts
metadata queries and specific Snapper and Snapper timer operations.
It does not share permissions with other applications.

## Dependencies

- Rust ≥ 1.92 (required by gtk4-rs 0.11 and glib 0.22)
- GTK ≥ 4.14 and libadwaita ≥ 1.5 (with their headers)
- Python 3, Polkit and systemd
- snapper with `snapperd` (package `snapper`)

```sh
# Fedora
sudo dnf install gtk4-devel libadwaita-devel snapper
# Debian/Ubuntu
sudo apt install libgtk-4-dev libadwaita-1-dev snapper
# Arch
sudo pacman -S gtk4 libadwaita snapper
```

## Build and run

```sh
cargo run --release
```

See [installation instructions](../README.md#build-test-and-install) for a complete installation including the helper.

## Permissions

Snapper's `ALLOW_USERS` and `SYNC_ACL` settings control ordinary access
to the configuration and the snapshots. Showing unchanged files requires read
permission on the corresponding folders.

## Structure

- `src/snapper.rs`: snapperd D-Bus proxy (zbus), types and operations with the shared
  session as a fallback. The list of changes is read with `GetFilesByPipe` (with `GetFiles`
  as a fallback on old snapper versions) and names are decoded losslessly (`\x??`, `\\`),
  including those that are not UTF-8.
- `src/systemd.rs`: snapper timers (those shipped with the package) through systemd's D-Bus.
- `src/privileged.rs`: running commands and reading progress.
- `src/admin.rs` and `src/admin_helper.py`: shared administrator session.
- `src/settings.rs`: settings, routines, new configuration and snapshot properties dialogs.
- `src/changes.rs`: changes tree, folder listing and search (with tests).
- `src/window.rs`: main window, configuration loading, D-Bus signals and actions. Its
  submodules hold the rest: `src/sidebar.rs` (configuration sidebar and saved window
  size), `src/snapshots.rs` (snapshot list, selection and menus) and `src/dialogs.rs`
  (create, delete, shortcuts and About).
- `src/browser.rs`: comparison state and folder operations.
- `src/detail.rs`: comparison widgets, actions, navigation and selection.
- `src/props.rs`: properties of a file in both versions.
- `src/ops.rs`: indicator of operations in progress.
- `src/history.rs`: changelog and path export.
- `src/i18n.rs`: external gettext catalogs and the language menu.
- `src/main.rs`: AdwApplication and shortcuts.

## Operation safety

- A single destructive operation (restore, rollback, delete) at a time per configuration.
- The snapshot selection is tied to its configuration; when switching configurations
  the list is cleared immediately.
- Every restore is revalidated against the comparison shown when confirming, and the
  confirmation says which volume is modified and which interval is undone.
- After deleting, the app checks what snapper really deleted.
- Restores with a very large number of paths are passed to snapper with `undochange -i`
  (a private temporary file) so as not to exceed the argument limit.

## Ideas

- GSettings and Flatpak packaging
  (needs `--system-talk-name=org.opensuse.Snapper` and
  `--system-talk-name=org.freedesktop.systemd1`; `pkexec` does not work inside Flatpak).
