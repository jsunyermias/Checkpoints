# Checkpoints reference

[README](../README.md) · [User guide](GUIDE.md) · [Screenshots](SCREENSHOTS.md) · **Reference** · [Architecture](ARCHITECTURE.md) · [Security](../SECURITY.md) · [Translations](../TRANSLATIONS.md) · [Contributing](../CONTRIBUTING.md)

---

What each part does, its limits and its safeguards. To learn to use it, start with the [user guide](GUIDE.md).

- [Features](#features): [snapshots](#snapshots), [configuration](#configuration), [automatic routines](#automatic-routines), [general](#general)
- [Rollback](#rollback)
- [Thin-provisioned LVM](#thin-provisioned-lvm)
- [Checkpoints Extension](#checkpoints-extension)
- [System tray](#system-tray)
- [The tour](#the-tour)
- [Permissions and preferences](#permissions-and-preferences)
- [Operation safety](#operation-safety)
- [Structure](#structure)
- [Ideas](#ideas)

> [!NOTE]
> The principle: the app shows and handles what [Snapper](http://snapper.io) already does, through its
> D-Bus API, its commands and its systemd timers. It stores no data of its own in Snapper and does not
> change how the system starts. It only goes further to get things back: copying items to another
> folder, and rolling back Btrfs subvolumes that `snapper rollback` does not handle.

It talks directly to `snapperd` over D-Bus (`org.opensuse.Snapper`, system bus), like the
`snapper` command, so it does not need to run as root.

## Features

### Snapshots

- Sidebar with the configurations: subvolume and number of snapshots, and three indicators
  (operation running, timeline snapshots enabled, and a padlock if your user has no permission).
- Pre/post pairs are grouped, as in `snapper list`.
- **Create** single, *pre* or *post* snapshots (closing an open *pre*), with any cleanup
  algorithm, the “important” mark, user data (`key=value, …`, like `--userdata`) and, for single
  ones, writable if wanted. On Btrfs, a single snapshot can be a copy of another one (`--from`),
  also from the context menu of that one. With “Command”, snapper takes one snapshot before a
  command and another after it (`--command`). The command runs as your user, without a terminal;
  snapper does not say whether it failed.
- On “/” with Btrfs, the list marks the **active** snapshot (the one the system runs from) and the
  **default** one (the one it will start from). “Set as default” in the context menu changes it
  (`snapper modify --default`). Neither appears if the system does not start from a subvolume that
  snapper knows. If the kernel is given a fixed one (`rootflags=subvol=…`), the app warns that the
  default may be ignored.
- **Properties**: a single dialog shows what cannot be changed (number, dates, user, type) and
  edits description, cleanup, “important”, user data and read-only (`snapper modify`). It opens
  from the snapshot page header and from the list's context menu. Snapshots can also be deleted.
- **Clean up now** by number, timeline or unchanged pre/post pairs (`snapper cleanup`), from the
  trash button beside the “Snapshots” heading. “Free up space” deletes only until there is enough
  free space (`--free-space`), always within the limits of the settings, and can include the other
  configurations on the same filesystem (`--path`). It is not offered on LVM, where deleting
  snapshots frees their pool and not the filesystem.
- What a dialog asks for is only done if the configuration still is the one of the subvolume that it showed: another
  program may have deleted it and created another with its name meanwhile.
- **Thin-provisioned LVM** volumes work as well as Btrfs subvolumes, with [some
  differences](#thin-provisioned-lvm).
- When deleting on Btrfs, the app can say when the space is really free (`delete --sync`).
- **Unmount** snapshots mounted separately (LVM): an eject button appears on the row of each
  mounted snapshot.
- **Search the snapshots** (the magnifier of the header, or <kbd>Ctrl</kbd>+<kbd>F</kbd>) by their description. The list
  changes while typing. Selecting everything then selects only what is found.
- **Multiple selection** with a circle on the left of each snapshot, file or folder. How many are
  selected shows in the bottom-left corner. In the browser, the circle beside the parent folder
  button selects or deselects everything shown. The selection is kept when changing folders or
  searching.
- **Context menu** (right click, long press, or the Menu key): on a snapshot, compare, properties,
  delete, cleanup and explore in Files; on a file or folder, properties, restore, explore in Files
  and copy the path. On one of several selected items, or in the empty space of the list, it acts
  on all of them: compare, delete (a single snapper call) and cleanup for snapshots, and with
  exactly two, the changelog between them; restore (a folder contributes everything that changed
  inside it) and copy for files.
- **Compare** opens up to four snapshots side by side. One refresh button updates them all. Each
  explorer shows the whole snapshot. From its menu it can show only what changed since then up to
  the current system (hiding unchanged files, or with the filter), without leaving the window.
- Each row shows its **cleanup algorithm** and a menu to change it: keep (no automatic cleanup),
  by number, timeline or unchanged pre/post pair.
- **Changes browser** in the style of Back In Time: folder tree with breadcrumbs, each entry
  marked as new, modified or deleted, and folders with the count of what changed inside. <kbd>Alt</kbd>+<kbd>↑</kbd>
  goes up one folder.
- Compare the snapshot with the current system or with any other snapshot. The button in the
  header says which two versions are shown and opens their selectors.
- Unchanged files are shown by default. They can be hidden from the snapshot's menu.
- **Filter** (new / modified / deleted).
- **Search** the changes (<kbd>Ctrl</kbd>+<kbd>F</kbd>) by path.
- **Changelog** groups the paths into added, modified and deleted, or shows them in chronological
  order. Its search (<kbd>Ctrl</kbd>+<kbd>F</kbd>) hides nothing: it highlights the matching rows, also those not loaded
  yet, and goes through them with the arrows, Enter and <kbd>Shift</kbd>+<kbd>Enter</kbd>. It belongs to the order
  shown: changing the order closes it and clears the text. **Save changelog** exports all pages of
  the active filter as text, in the order shown. The groups use the already loaded comparison and
  do not include file contents. The dates are read from the new version when that order is chosen:
  the last change of the contents or attributes of each item (`ctime`). Nothing records when
  something was deleted, so the date of the closest folder that still exists is given as the
  latest possible one.
- **Properties** of each file or folder in both versions: type, size, permissions, owner, group,
  date, link target and extended attributes (`snapper xadiff`), with the changes highlighted. For
  files with other contents, of any type, a bar shows how much changed and where, byte by byte in
  small files and up to blocks of 4 KiB in large ones, with a ruler of positions in the file. An
  indicator follows the pointer, the finger or the arrow keys, and stays where it is left. It
  tells the exact position and sticks to the edges of the changes when it is close to them. Files
  over 64 MiB are only compared on request, and it can be stopped. On Btrfs, what both versions
  share on disk is not read.
- **Restore** an item, the current folder or the search results (`snapper undochange`), with
  progress taken from snapper's verbose output (`-v`) and any warnings it gives. The confirmation
  lists every path it will change, grouped as in the changelog.
- **Restore to another folder**, from the same confirmation: copies the items as they were in the
  snapshot and leaves the current system as it is. They go inside a new folder with the name of
  the one that contained them (a single file or folder goes on its own), and nothing is
  overwritten: if the name is taken, “(2)” is added. Items that did not exist in the snapshot are
  left out. Permissions and dates are kept, but not owners, extended attributes or special
  permissions, as it is the user who writes. The helper is only asked for what the user cannot
  read.
- **Roll back to a snapshot**, from its menu, that of its page or Compare. On Btrfs a small window
  asks how: file by file or the entire subvolume. On LVM it is always file by file. Between two
  snapshots the entry is “Undo all changes” instead, as only what changed from one to the other is
  undone.
- **File by file** undoes all the changes listed, and only those: `undochange` gets their paths. If Snapper
  could not undo some of them, a notice says how many and which.
  For the entire subvolume, see [Rollback](#rollback).
- When undoing the changes between two snapshots, each file that changed between them returns to
  its version in the first one even if it changed again afterwards: those later changes are lost.
  Other files are not touched. The dialog says so.
- Restores only use what is shown: if the comparison changes (or the list has not been updated
  yet), properties, changelog or selection opened with the previous one can no longer be used to
  restore, and the app says so.
- **Operations indicator** at the foot of the sidebar (without overflowing it; with the window
  collapsed, at the foot of the window): progress ring and title; clicking it expands the details
  and warnings of each operation.
- Explore the snapshot in Files, from its root folder.

### Configuration

The settings button at the left of the header bar, or <kbd>Ctrl</kbd>+<kbd>,</kbd>

- Timeline snapshots: enable, clean up and limits per hour/day/week/month/quarter/year.
- Cleanup by number (accepts `2-10` ranges), empty pre/post pairs, space limits.
- On Btrfs without quotas, “Set up” in the Space group does what `snapper setup-quota` does
  (snapperd's `SetupQuota`, allowed to the configuration's users). With quotas, each snapshot row
  shows the space only it uses (both, for a pre/post pair), like the “Used Space” column of
  `snapper list`.
- Access (`ALLOW_USERS`, `ALLOW_GROUPS`, `SYNC_ACL`) and advanced options. If the user may not
  read the configuration, its settings are read as administrator.
- Create configurations (main menu), choosing the template if there are several and the users and
  groups with access. The button beside the path lists the mounted Btrfs subvolumes that have no
  configuration, except those with swap in use and the `.snapshots` ones. Snapper insists on
  creating `.snapshots` itself; if an empty subvolume is already mounted there from fstab (a
  common layout for “/”), the app offers to keep it: it unmounts it for a moment, lets snapper
  create the configuration, removes the new empty subvolume and mounts the original again, also if
  something fails. Edit, hide or delete them from their context menu in the sidebar. “Show hidden
  subvolumes” in the main menu shows the hidden ones, dimmed, and then reads “Hide subvolumes
  again”. Hiding only affects this list (`~/.config/snapper-gtk/sidebar.ini`): their snapshots and
  routines go on.
- All changes are applied together when the dialog closes.

### Automatic routines

In the main menu.

- Enable/disable `snapper-timeline.timer`, `snapper-cleanup.timer` and `snapper-boot.timer`, with
  next and last run, and a button to run them now.
- Which configurations get timeline snapshots.

### General

- Adaptive layout and remembered window size: the sidebar collapses below 600 sp and, from 1300
  sp, subvolumes, snapshots and the changes browser are shown side by side.
- Updates itself from snapperd signals.
- The list already updates itself from snapper notifications, so refreshing is rarely needed.
- These are the [shortcuts](#shortcuts).
- F5 reads the configurations again: if they are the same, it updates the panel (snapshots,
  permissions, timeline) and the list of the open one without losing the selection; if they were
  created or deleted elsewhere, it rebuilds the panel.
- When saving a snapshot's properties, or changing its cleanup (one or several), only what was
  changed is saved; the rest is read again right before, in case it changed elsewhere. There is
  only one modification at a time per configuration in Checkpoints, so that two of its own never read the same data and
  overwrite each other.
- When enabling or disabling a routine, the app waits for systemd to finish (it queues the
  command) and checks the result (enabled and running, or disabled and stopped); the switch and
  the text always show the real state. If its state cannot be read, the app says so, and it is not
  confused with “not installed” or “stopped”. While systemd is starting or stopping it, or a
  command for that routine is running, the switch and “Run now” are locked.

### Shortcuts

| Keys | What they do |
| --- | --- |
| <kbd>Ctrl</kbd>+<kbd>N</kbd> | New snapshot |
| <kbd>Space</kbd> | Select the focused snapshot, folder or file |
| <kbd>Enter</kbd> | Open it |
| <kbd>Ctrl</kbd>+<kbd>A</kbd>, <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>A</kbd> | Select and deselect all |
| <kbd>Alt</kbd>+<kbd>Enter</kbd> | Properties |
| <kbd>Delete</kbd> | Delete the snapshot |
| <kbd>Ctrl</kbd>+<kbd>F</kbd> | Search |
| <kbd>Ctrl</kbd>+<kbd>L</kbd> | Write the path |
| <kbd>Ctrl</kbd>+<kbd>C</kbd> | Copy the path |
| <kbd>Alt</kbd>+<kbd>↑</kbd> | Parent folder |
| <kbd>Alt</kbd>+<kbd>M</kbd> | More options |
| <kbd>F5</kbd>, <kbd>Ctrl</kbd>+<kbd>R</kbd> | Refresh |
| <kbd>Ctrl</kbd>+<kbd>,</kbd> | Settings of the configuration |
| <kbd>F10</kbd> | Main menu |
| <kbd>Menu</kbd>, <kbd>Shift</kbd>+<kbd>F10</kbd> | Context menu |
| <kbd>Ctrl</kbd>+<kbd>?</kbd> | Shortcuts |
| <kbd>Ctrl</kbd>+<kbd>W</kbd>, <kbd>Ctrl</kbd>+<kbd>Q</kbd> | Close |

## Rollback

**The entire subvolume** can go back wherever it is on Btrfs, with an optional description,
cleanup and user data for the snapshot that keeps the previous contents. The app reads how the
system mounts the subvolume and adapts to it; it never changes the boot loader or fstab.

- If “/” starts from Btrfs's default subvolume, it uses `snapper --ambit classic rollback`. That
  subvolume has to be a writable snapshot of Snapper, as in openSUSE; it is not offered on read-only
  systems, which roll back in another way.
- If the subvolume is found by its name (`rootflags=subvol=…`, `subvol=…` in fstab, or a folder of
  another subvolume), which that command ignores, a writable copy of the snapshot takes its name,
  and what was there becomes the contents of a new snapshot. The subvolumes inside it, such as
  `.snapshots`, go along.

If it is in use, as “/” always is, the change is seen after restarting, and until then everything
written there stays in the new snapshot.

It is refused, saying why, if:

- it is mounted by `subvolid=`, is not in fstab, or fstab names another disk;
- another rollback waits for a restart;
- something mounted inside would be lost of sight;
- a subvolume inside it has no place in the snapshot;
- no kernel in a separate `/boot` has its modules in the snapshot. If only those of the newest
  kernel are missing, the dialog tells which one to choose at boot. The check only knows the usual names of
  the kernels (`vmlinuz-VERSION`, and those of Arch). With others, such as unified images, the dialog says that it
  could not check them. It never proves that the system will boot.

What the dialog shows is what is done: if anything of it changes before confirming, it is refused and nothing
is touched. If a step fails, the previous ones are undone. If one of them cannot be undone either, or other programs
could already see the copy in its place and write to it (its mounts are checked when the step fails: one that has come
and gone in between is not noticed), it stops without deleting anything and says where the
previous contents are. That plan is about which subvolumes are used, not what they contain: a snapshot that is not
read-only is restored as it is at that moment.

The description, cleanup and user data are for the new snapshot that keeps the previous contents. Without a cleanup
it stays until you delete it, except with `snapper rollback`. There, Snapper gives the cleanup by number to
that snapshot if no other is chosen, and to the one the system started from if it had none, so both will be deleted some
day like the others. It also puts the description and the user data on the copy that starts the system.

### After a power cut

A power cut in the middle of the rollback of an entire subvolume leaves it either as it was or rolled back, and
the previous contents are always somewhere. But `.snapshots` and the other subvolumes inside it may be left in
a provisional one, called like the subvolume with `.checkpoints-` and eight characters added, and have to be put
back by hand.

**1. Put the subvolumes back.** Open the top of the filesystem and look for the provisional one (here the
subvolume is `root`, in `/dev/sda3`):

```sh
sudo mount -o subvolid=5 /dev/sda3 /mnt
sudo btrfs subvolume list /mnt | grep checkpoints-
```

For each subvolume listed *inside* it, such as `root.checkpoints-1a2b3c4d/.snapshots`, give it its
place again. Leave those inside `.snapshots` alone: they move with it. Only do this with
subvolumes of the list, which just change their name:

```sh
sudo mv -T /mnt/root.checkpoints-1a2b3c4d/.snapshots /mnt/root/.snapshots
```

If the list is empty, there is nothing to do. Otherwise, restart now: Snapper has its snapshots again.

**2. Do not delete the provisional one yet.** Depending on the moment of the cut, it may be **what you had
before the rollback**. The rollback always takes a snapshot of that first, so ask which snapshots were taken of
the provisional one. Open the top of the filesystem again, and:

```sh
sudo btrfs subvolume show /mnt/root.checkpoints-1a2b3c4d
```

- **There is something under `Snapshot(s):`**, before the line `Quota group:` if there is one. It is **what you had**, and the rollback is done.
  Keep it. The newest snapshot of that list has the same, except what was written in the last moment.
- **There is nothing under it.** It is a copy that the rollback did not get to use, or no longer needed. If
  `findmnt -t btrfs` does not list it as mounted and there is nothing of yours inside, `sudo btrfs subvolume delete` with
  its path removes it.
- **Snapshots have been deleted since the cut, by you or by the automatic cleanup, or you have any doubt.** Keep it: the list may lack the one that told
  it. Look inside, and copy what you need before deciding.

It does no harm there: it only takes the space of what is different.

## Thin-provisioned LVM

Thin-provisioned LVM volumes (ext4 or xfs) work as well as Btrfs subvolumes. New Configuration
accepts the volume's mount point. Snapper's own detection reports such a volume as plain ext4 or
xfs and refuses it, so the application passes `--fstype lvm(ext4)` or `lvm(xfs)` when the path is
on one of those filesystems.

Like snapper's own commands, the browser only has the snapshots mounted while it reads them: when
comparing it reads type and size of every changed item at once and keeps them, and the properties
page or a folder with unchanged files mounts them just for that read (snapperd unmounts them
shortly after). Opening in Files uses snapper's “mount”, which stays until “Unmount”. Rollback and
the Space settings (Btrfs quotas) are only offered on Btrfs.

On Fedora, SELinux only labels `.snapshots` for `/`, `/home` and `/var/home`. For a configuration
elsewhere, on LVM or Btrfs, label it first or snapperd cannot create snapshots there:

```sh
sudo semanage fcontext -a -t snapperd_data_t '/srv/data/\.snapshots(/.*)?'
sudo restorecon -R /srv/data
```

Snapper 0.10.6 mounts these snapshots where only snapperd sees them ([bug](https://bugzilla.suse.com/show_bug.cgi?id=1216191)),
and `snapper undochange` would then delete the new files without restoring the others. The application checks
that what is mounted is really that snapshot before reading or restoring, and otherwise refuses without touching anything:
see [the solution](GUIDE.md#problems-and-questions).

`tools/test-vm.sh` builds a small [virtual machine with LVM thin volumes](ARCHITECTURE.md#lvm-thin-test-environment)
for testing.

## Checkpoints Extension

An optional extension for GNOME Shell 48 to 51, [installed separately](../README.md#checkpoints-extension).

- The menu lists the configurations that are not hidden in Checkpoints and their latest snapshots,
  with pre/post pairs in one row, and can show more. It takes up to half the height of the screen,
  and then scrolls.
- It is in the top bar or in the quick settings. There its list takes up to a third of the height of
  the screen, and the width and the style are those of GNOME.
- In the top bar, its menu is as wide as its preferences say, between 300 and 1000 pixels, and has
  the style of GNOME Shell, light or dark. The questions always have that of GNOME Shell.
- It opens a snapshot in Checkpoints or in Files, and deletes it.
- **New snapshot** has the same options as in Checkpoints: type, description, cleanup, important,
  user data, read-only, copy of another one and command.
- **Clean up now** runs the algorithms that are turned on in the settings of the configuration.
  The button is dimmed if there are none.
- Creating, deleting and cleaning up ask first, and a notice says how it went.
- It reads the snapshots when the menu opens, and again if something changes while it is open or
  with the refresh button. With the menu closed it asks nothing, so snapperd can stop when idle.
- It only has the permissions that Snapper gives to the user (`ALLOW_USERS`, `ALLOW_GROUPS`). It
  never uses the administrator helper: without permission, the row says so and opens Checkpoints.
- It is in the language of the session, with the catalogs of Checkpoints.

The button in **About Checkpoints** installs the one of the same version in
`~/.local/share/gnome-shell/extensions`, without downloads, and turns it on for the next session. It
does nothing if a package already installed it for the whole system.

## System tray

The same panel for the desktops with a system tray. It was tested with the versions of Debian 13 and newer:
KDE Plasma 6.3 to 6.8, XFCE 4.20 and LXDE (lxpanel 0.11.1).

- They are two programs. `snapper-gtk --tray` reads Snapper and does what is asked for. It starts the one with
  the icon and the panel, and what one says to the other are lines of JSON. In KDE Plasma it is
  `checkpoints-tray-qt`, and in the others `checkpoints-tray-gtk`, with GTK 3. If only one is installed, that one.
- It has the style, the colors and the icons that the user has in the desktop. With GTK 3, **Appearance** in dark
  asks the theme for its dark version, if it has one.
- XFCE takes the icon with StatusNotifierItem and draws its menu. LXDE uses the old tray of X11.
- The panel has the latest snapshots of each configuration that is not hidden, and opens, explores and
  deletes them and cleans up. It asks inside the panel. **New snapshot** opens the dialog of the application.
- It follows the same rules as the extension: it only asks Snapper while it is open, and only with
  the permissions that Snapper gives to the user.
- It opens beside the icon, next to the bar, whichever side it is on. In Wayland it is a layer-shell surface,
  outside the space of the bars. Plasma gives the position of the icon multiplied by the scale of its
  screen, so it is undone with the real scale of each one (`tray/qt/place.cpp`).
- **Show in the system tray** creates `io.github.jsunyermias.Checkpoints.Tray.desktop` in
  `~/.config/autostart`, and deleting that file ends it.

## The tour

It is the window of the application in another process (`snapper-gtk --tour`) with a snapperd of its own,
without the system bus, that only answers what is read. Its example files are in a temporary folder that is
deleted at the end. `~/.config/snapper-gtk/tour` says that it was already shown.

## Permissions and preferences

### Snapper permissions

`ALLOW_USERS` and `ALLOW_GROUPS` decide who can use a configuration without
being root, and `SYNC_ACL` gives them access to the `.snapshots` folder. Showing unchanged files
also requires read permission on the corresponding folders.

### Administrator session

The interface runs as the current user, and what snapperd allows goes over
D-Bus. When opening Settings, Routines, New Configuration or a file's Properties, or for an operation
that needs administrator permissions, Polkit authorizes a private helper. Checkpoints reuses that
session until it closes, or until five minutes pass without using it. If the helper ends earlier, authorization is requested again on the next
access. The app does not store the password or change Polkit rules, and restoring and deleting
still ask for confirmation. The helper only accepts metadata queries, reading items of a snapshot to
copy them, and specific operations of Snapper and its timers. It does not share permissions with other
applications.

### Preferences

Hidden subvolumes, language, appearance and window size belong to each user. They are
in `~/.config/snapper-gtk` (`$XDG_CONFIG_HOME`) and nothing of them needs an administrator. The
extension reads the hidden subvolumes of the user of the session, and its own preferences are in
GSettings (`org.gnome.shell.extensions.checkpoints`). The previews (`make preview`)
have their own, in `.preview`. What applies to everyone are the settings of each Snapper
configuration and the routines.

## Operation safety

- A single destructive operation (restore, rollback, delete) at a time per configuration, in the application.
  Other programs, such as the extension or the automatic cleanup, may act meanwhile: a snapshot is checked to
  still be the one that was shown right before comparing it, deleting it, editing it, restoring from it, opening
  it in Files or unmounting it. This holds however long the page was open, as Snapper gives the number of the last
  one again after deleting it, and also if the name of the configuration is given to another subvolume. When something is changed, Snapper is also told not to let other programs delete
  snapshots of that configuration in the meantime. Two snapshots of the same user taken in the
  same second, the first of them already deleted, cannot be told apart if only their properties differ.
  Editing a snapshot writes all its properties, as Snapper has no other way: what another program changes in the
  same instant may be lost.
- A rollback checks everything again in the helper before changing anything, exchanges the names
  at once (`renameat2`), so there is always a subvolume to start from, and undoes the previous
  steps if one fails.
- The snapshot selection is tied to its configuration; when switching configurations the list is
  cleared immediately.
- Every restore is revalidated against the comparison shown when confirming, only touches the
  items shown, and the confirmation
  says which volume is modified and which interval is undone.
- After deleting, the app checks what snapper really deleted.
- Restores with a very large number of paths are passed to snapper with `undochange -i` (a private
  temporary file) so as not to exceed the argument limit.

## Structure

Two packages of Cargo, in one program. `core/` (`checkpoints-core`) is what the application does, with its
tests, and does not depend on GTK. `src/` is the interface. What can be done without widgets goes in the first.

### Logic

- `core/src/snapper.rs`: snapperd D-Bus proxy (zbus), types and operations with the shared session as a
  fallback. The list of changes is read with `GetFilesByPipe` (with `GetFiles` as a fallback on
  old snapper versions) and names are decoded losslessly (`\x??`, `\\`), including those that are
  not UTF-8.
- `core/src/systemd.rs`: snapper timers (those shipped with the package) through systemd's D-Bus.
- `core/src/privileged.rs`: running commands and reading progress.
- `core/src/admin.rs` and `core/src/admin_helper.py`: shared administrator session.
- `core/src/changes.rs`: changes tree, folder listing and search (with tests).
- `core/src/listing.rs`: what the list says of a snapshot. `core/src/edit.rs`: creating, changing and
  deleting snapshots. `core/src/mounting.rs`: mounting them only while they are read.
- `core/src/comparison.rs`: what the page of a snapshot is comparing.
- `core/src/folders.rs`: the folders of the Compare window.
- `core/src/attributes.rs`: properties of a file. `core/src/tally.rs`: how much of it changed.
- `core/src/copying.rs`: copies items to another folder.
- `core/src/changelog.rs`: the changelog as text.
- `core/src/values.rs`: what can be written in the settings.
- `core/src/preferences.rs`: what is remembered for the next start.
- `core/src/demo.rs`: the example snapperd of the tour.
- `core/src/tray.rs`: what the panel of the system tray shows and does. `tray/qt` and `tray/gtk`: its icon and its window.
- `core/src/packages.rs`: the new versions of the packages of the extension and the panels, through PackageKit.
- `core/src/i18n.rs`: external gettext catalogs.

### Interface

- `src/companion.rs`: the extension in About. The binary has its files, so that it can install the
  one of its version in `~/.local/share/gnome-shell/extensions`, only when asked, and turn it on
  in the settings of the user. Once installed, it is brought up to date when the application opens, and the new
  versions of the packages are offered. It leaves alone the one that a package installed.
- `src/settings.rs`: settings, routines, new configuration and snapshot properties dialogs.
- `src/window.rs`: main window and its actions. Its submodules hold the rest: `src/loading.rs`
  (reading the configurations and the list, D-Bus signals), `src/locks.rs` (one operation at a time
  per configuration), `src/sidebar.rs` (configuration sidebar and saved window size),
  `src/snapshots.rs` (snapshot list, selection and menus) and `src/dialogs.rs` (create, delete,
  shortcuts and About).
- `src/panes.rs`: how the parts of that window are built.
- `src/widgets.rs`: rows, menus and keys that several windows use.
- `src/detail.rs`: the changes page of a snapshot. Each of these depends only on those after it, and on
  the window: `src/history.rs` (changelog and path export), `src/entry.rs` (an item in the lists, and
  its menu), `src/props.rs` (properties of a file in both versions) and `src/restore.rs` (restoring and
  going back to a snapshot).
- `src/versions.rs`: the lists to choose which two versions are compared.
- `src/elsewhere.rs`: restore to another folder.
- `src/content.rs`: how much of a file changed, and where.
- `src/filemap.rs`: the bar that shows it, with its ruler and indicator.
- `src/selection.rs`: selection circles and counter shared by the lists.
- `src/multicompare.rs`: the Compare window.
- `src/breadcrumbs.rs`: path bar of the changes browser.
- `src/menu.rs`: icons and custom rows of the menus.
- `src/icons.rs`: the symbolic icons for the desktops whose theme does not have them, from
  `data/fallback-icons`. After a change, `python3 tools/build-icons.py`.
- `src/appearance.rs`: light, dark or system appearance.
- `src/related.rs`: opens the other applications of the project from the main menu, if installed.
- `src/ops.rs`: indicator of operations in progress.
- `src/motion.rs`: how things appear and disappear, unless the system has animations turned off.
- `src/tour.rs`: the tour.
- `src/language.rs`: the language menu and the direction of the text.
- `src/main.rs`: AdwApplication and shortcuts.

### Extension

- `extension/`: Checkpoints Extension, for GNOME Shell. It is a separate program: nothing else of
  the application depends on it, and without the application it only says so. `snapper.js` talks
  to snapperd, `extension.js` is the menu, `dialogs.js` asks before changing anything and
  `create.js` is the form of a new snapshot, which has to offer the same as `src/dialogs.rs`.
  `prefs.js` is the window of preferences, whose keys are in `schemas/`, with their compiled form: after a
  change, `glib-compile-schemas extension/schemas`. It
  uses the permissions of the user (`ALLOW_USERS`), never the administrator helper, and the texts
  of the application.

## Ideas

- GSettings and Flatpak packaging (needs `--system-talk-name=org.opensuse.Snapper` and
  `--system-talk-name=org.freedesktop.systemd1`; `pkexec` does not work inside Flatpak).
