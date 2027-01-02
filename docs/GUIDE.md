# Checkpoints user guide

[README](../README.md) · **User guide** · [Screenshots](SCREENSHOTS.md) · [Reference](DETAILS.md) · [Architecture](ARCHITECTURE.md) · [Security](../SECURITY.md) · [Translations](../TRANSLATIONS.md) · [Contributing](../CONTRIBUTING.md)

---

From the first snapshot to getting a file back. For every detail, see the [reference](DETAILS.md).

- [What a snapshot is, and what it is not](#what-a-snapshot-is-and-what-it-is-not)
- [Install](#install)
  - [Updates](#updates)
  - [Remove it](#remove-it)
- [First steps](#first-steps)
- [Take a snapshot](#take-a-snapshot)
- [See what changed](#see-what-changed)
- [Get something back](#get-something-back)
- [Automatic snapshots and cleanup](#automatic-snapshots-and-cleanup)
- [Use it without the administrator password](#use-it-without-the-administrator-password)
- [Checkpoints Extension](#checkpoints-extension)
- [System tray](#system-tray)
- [Command line](#command-line)
- [Problems and questions](#problems-and-questions)

## What a snapshot is, and what it is not

A snapshot keeps a subvolume as it was at a moment. It takes almost no space at first, because it
shares its data with the current system, and grows as the files change or are deleted.
[Snapper](http://snapper.io) takes and cleans up the snapshots; Checkpoints shows them and asks
Snapper to work with them.

> [!IMPORTANT]
> - **It is not a backup.** Snapshots are on the same disk: if it fails, they are lost with it.
> - **It only contains its subvolume.** What is in another subvolume or disk inside that folder is
>   not in the snapshot. This is often the case of `/home` in the snapshots of `/`.

It works with Btrfs subvolumes and with thin-provisioned LVM volumes with ext4 or xfs.

## Install

Download the package from the [latest release](https://github.com/jsunyermias/Checkpoints/releases/latest)
and install it from the folder where it was saved, with its version instead of `X.Y.Z`:

| System | Command |
| --- | --- |
| Debian 13, Ubuntu 24.04 or newer | `sudo apt install ./checkpoints_X.Y.Z_amd64.deb` |
| Fedora 44 | `sudo dnf install ./checkpoints-X.Y.Z-1.fc44.x86_64.rpm` |
| Arch Linux | `sudo pacman -U checkpoints-X.Y.Z-1-x86_64.pkg.tar.zst` |

They are for x86_64 computers and install Snapper too. For other systems, or another processor,
[build it from the sources](../README.md#build-test-and-install).

### Updates

On Debian and Ubuntu, add the APT repository once, and new versions arrive with the rest of the system:

```sh
curl -fLO https://jsunyermias.github.io/Checkpoints/checkpoints-repository.deb
sudo apt install ./checkpoints-repository.deb
sudo apt update
sudo apt install checkpoints
```

It has `checkpoints`, `checkpoints-extension`, `checkpoints-tray-qt` and `checkpoints-tray-gtk`. To stop
using it, `sudo apt purge checkpoints-repository`. On Fedora and Arch Linux there is no repository: for a
new version, install its package in the same way as the first one.

Checkpoints also looks after what is installed on top of it when it opens:

- The extension installed from **About Checkpoints** or from its zip is changed for the one of the same
  version, without a password or downloads.
- If the repositories of the system have a new version of the package of the extension or of a panel of the
  system tray, it says so once a day, with an **Update** button that asks for the password. It uses PackageKit;
  without it, update with the package manager.

In both cases, log out and in again to start using the new one.

### Remove it

Use `sudo apt remove checkpoints`, `sudo dnf remove checkpoints` or
`sudo pacman -R checkpoints`. The configurations and snapshots belong to Snapper and stay.

> [!WARNING]
> On Fedora, `dnf` also removes Snapper if it was only installed for Checkpoints, and then no more
> automatic snapshots are taken. To keep it, run `sudo dnf mark user snapper` first.

## First steps

The first time, a short tour shows what each part is for, with example snapshots: nothing of your
system is read or changed until it ends. **Tour**, in the main menu, shows it again.

Checkpoints lists the **configurations** of Snapper on the left. Each one is a subvolume with its
settings and its snapshots. If your distribution already set up Snapper, they are there. If not:

1. Open the main menu and choose **New configuration…**
2. Write the path of the subvolume, such as `/home`, or choose it with the button beside the path.
   It lists the mounted Btrfs subvolumes without a configuration.
3. The name is suggested. Keep `root` for `/`: other programs, such as the hooks of some
   package managers, look for that name.
4. Optionally, add the users and groups that can use it
   [without the administrator password](#use-it-without-the-administrator-password).

Snapper creates the subvolume `.snapshots` inside. If your system already mounts an empty one
there, common for `/`, Checkpoints offers to keep using it.

To stop seeing a configuration without changing it, choose **Hide** in its context menu. **Show
hidden subvolumes** in the main menu brings it back.

## Take a snapshot

Press **+** or <kbd>Ctrl</kbd>+<kbd>N</kbd>. A description is enough for most cases; it also makes it easier to find it
later with the search (<kbd>Ctrl</kbd>+<kbd>F</kbd>). The other options are:

- **Type.** *Single* is the usual one. *Pre* and *Post* are a pair, before and after a change.
  *Command* runs a command and takes both around it.
- **Cleanup.** Which automatic cleanup may delete it: by number, timeline, if unchanged, or none, to keep it.
- **Important.** It counts towards the separate limit for important snapshots.

> [!TIP]
> Good moments are before an update, before changing the configuration of the system, or before a
> large change in your files.

## See what changed

Open a snapshot to browse it. New, modified and deleted items are marked, and folders say how many
changes they contain. It is compared with the current system, or with another snapshot chosen
with the button of the header.

- **Filter** shows only what is new, modified or deleted.
- **Search changes** (<kbd>Ctrl</kbd>+<kbd>F</kbd>) looks for a path in the whole comparison.
- <kbd>Space</kbd> selects the item with the focus, and <kbd>Enter</kbd> opens it. It is the same in the list of snapshots.
- **Changelog** lists all the paths, by operation or by date, and can save them as text.
- **Properties** of an item compares both versions: size, permissions, owner, dates, and which
  parts of its contents changed.
- **Compare**, with several snapshots selected, shows up to four side by side.
- **Explore in Files** opens the snapshot in your file manager, to open or copy from there.

## Get something back

There are three ways, from the smallest to the largest effect:

| You want | Use | The current system |
| --- | --- | --- |
| A copy of how it was | **Restore to another folder…** | Does not change |
| Some files or folders as they were | **Restore…** | Only those change |
| Everything as it was | **Roll back to this snapshot** | The whole subvolume changes |

**Restore…** is in the context menu of files and folders. The confirmation lists what will change.
The same confirmation has the
button **Restore to another folder…**: it copies the items to a folder of yours, never over
something that exists. The copies belong to you.

> [!CAUTION]
> Restoring replaces what is there now, and deletes what did not exist in the snapshot. What is
> replaced is not kept, so take a snapshot first if you may need it.

**Roll back to this snapshot** is in the menu of the snapshot. On Btrfs it asks how:

- **File by file** undoes each change right away. What is there now is not kept. On `/`, doing
  this while the system is running can make it unstable.
- **Entire subvolume** puts a copy of the snapshot in its place, and keeps what is there now in a
  new snapshot, so that you can go back. If the subvolume is in use, as `/` always is, restart soon:
  what is written until then stays in that new snapshot.

If the system does not start, Checkpoints cannot help from there. Some distributions list
the snapshots in the boot menu; Checkpoints neither adds nor changes those entries.

## Automatic snapshots and cleanup

Two things have to be on, and both are in **Automatic routines**, in the main menu:

1. The routine, for the whole computer: *Timeline snapshots* takes them every hour, *Automatic
   cleanup* deletes the old ones and *Snapshot at boot* takes one of `root` when starting.
2. Which configurations get timeline snapshots.

How many are kept is in the settings of each configuration (<kbd>Ctrl</kbd>+<kbd>,</kbd>): so many per hour, day, week,
month, quarter and year; a number for the others; and a limit of space, which needs Btrfs quotas.
The cleanup button beside **Snapshots** applies the same limits right away. Snapshots without
a cleanup algorithm are never deleted automatically.

## Use it without the administrator password

By default only the administrator may use a configuration. A padlock marks those that your user
may not. In the settings of the configuration, under **Access**:

- **Users** or **Groups**: who can list, create, compare and delete its snapshots.
- **Grant access to the .snapshots folder**: they can also explore the contents.

Give access only to those you trust: they can see earlier versions of the files of the subvolume,
as far as the permissions of each file let them, and delete its snapshots. Settings, restores of
protected files, rollbacks and routines may still ask for the password.
It is asked once and lasts until Checkpoints closes.

## Checkpoints Extension

It puts the snapshots in the top bar of GNOME Shell (48 to 51), or in its quick settings. It is optional and is
[installed separately](../README.md#checkpoints-extension); the simplest way is its button in
**About Checkpoints**. Log out and in again to start using it.

For each subvolume, the menu has its latest snapshots and two buttons: a new snapshot, and the
cleanup with the algorithms turned on in its settings. On a snapshot, a click opens it in
Checkpoints, and its buttons explore it in Files or delete it. Creating, deleting and cleaning
always ask first.

To change where it appears, open the **Extensions** application of GNOME and then the settings of
Checkpoints Extension. **Show in** chooses the top bar or the quick settings. In the top bar you can
also choose the width of the menu and whether it is light, dark or the same as GNOME. The changes apply at once.

It never asks for the administrator password, so it needs
[access to the configuration](#use-it-without-the-administrator-password). It does not show the
subvolumes that you hide in Checkpoints.

## System tray

Install the package of your desktop: [`checkpoints-tray-qt`](../README.md#system-tray) for KDE Plasma, or
`checkpoints-tray-gtk` for XFCE and LXDE. Then **Show in the system tray**, in the main menu, puts there an
icon that opens the same panel. It also appears when the session starts, until you turn it off in the same
place. GNOME has no system tray; there, use the extension.

## Command line

```sh
snapper-gtk                           # open it
snapper-gtk --config home             # open this configuration
snapper-gtk --config home --snapshot 42
snapper-gtk --action new-snapshot     # or routines, or new-config
snapper-gtk --tour                    # only the tour, with example data
snapper-gtk --tray                    # only the icon of the system tray
```

The three actions are also in the context menu of the application icon.

## Problems and questions

### “Could not connect to snapperd”

Snapper is missing or its service does not start. Check it with
`snapper list-configs` and `journalctl -u snapperd`.

### There are no configurations, but I have Btrfs

Snapper needs one for each subvolume:
see [First steps](#first-steps). If you hid them all, use **Show hidden subvolumes**.

### “No permission”

Your user has no access to that configuration: see
[the section about it](#use-it-without-the-administrator-password).

### “Cannot read snapshot contents”

Turn on **Grant access to the .snapshots folder**.

### It never asks for the password and says it is not authorized

Your desktop has no
Polkit agent running. GNOME has its own; in others it is a separate program.

### Timeline snapshots are not taken

Check both the routine and the configuration in
**Automatic routines**. The routine shows its last and next run.

### I deleted snapshots and there is no more free space

The space is only freed when no other
snapshot uses the same data, and Btrfs does it in the background. When deleting, **Tell me when
the space is free** waits for it. With Btrfs quotas set up, in the **Space** settings, each
snapshot shows how much only it uses.

### It says that a subvolume cannot be rolled back

The dialog says why. The rollback adapts to how the
system mounts the subvolume and never edits fstab or the boot loader, so some layouts are
not possible: see [the cases](DETAILS.md#rollback). *File by file* and *Restore to another folder* still work.

### It says that this version of Snapper has a bug with LVM

Snapper 0.10.6, the one in Debian 13 and Ubuntu 24.04,
[has it](https://bugzilla.suse.com/show_bug.cgi?id=1216191), and newer versions do not. The snapshots are right, but only
Snapper sees them, so it would delete new files without bringing back the others. Checkpoints
does not restore until it is solved. Update Snapper or, if your distribution has no newer version, run
`sudo systemctl edit snapperd`, write these two lines, save and restart the computer:

```ini
[Service]
PrivateMounts=no
```

### The power went out during a rollback

The system starts as it was or already rolled back. If
Snapper then finds no snapshots, or a folder with `.checkpoints-` in its name is left, do not delete anything: follow [these steps](DETAILS.md#after-a-power-cut).

### It cannot create snapshots on Fedora outside `/` and `/home`

SELinux needs a label there: see
[LVM and SELinux](DETAILS.md#thin-provisioned-lvm).

### The extension does not appear

It needs GNOME Shell 48 to 51 (`gnome-shell --version`), a new session
after installing it, and to be on: `gnome-extensions enable checkpoints@jsunyermias.github.io`.

### The icon of the system tray does not appear

Install `checkpoints-tray-qt` (KDE Plasma)
or `checkpoints-tray-gtk` (XFCE and LXDE) and turn it on in the main menu. If the panel of your
desktop has no system tray (in XFCE and LXDE it can be removed), add it to the panel.

### The language is not mine

Choose it in **Language**, in the main menu, and restart Checkpoints. To
correct a translation or add one, see the [translation guide](../TRANSLATIONS.md).

### Where are my preferences?

In `~/.config/snapper-gtk`: language, appearance, window size and
hidden subvolumes. Everything else belongs to Snapper.

---

Something else? [Open an issue](https://github.com/jsunyermias/Checkpoints/issues) with the versions
of Checkpoints, Snapper and your distribution. For security problems, follow
[these steps](../SECURITY.md#reporting).
