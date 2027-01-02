# Checkpoints

A GNOME-style graphical interface for [Snapper](http://snapper.io), written in
Rust with GTK 4 and libadwaita. It exposes Snapper's existing functionality
through snapperd, its command-line tools and its systemd timers. It does not
introduce a separate snapshot engine or store additional Snapper data.

[![Checkpoints — Snapshot list and cleanup policies](docs/overview.png)](docs/SCREENSHOTS.md)

**[User guide](docs/GUIDE.md)** · [Screenshots by task](docs/SCREENSHOTS.md) ·
[Detailed documentation](docs/DETAILS.md) · [Releases](https://github.com/jsunyermias/Checkpoints/releases)

## Features

- Browse configurations and snapshots, including paired pre/post snapshots.
- Create, edit, clean up and delete snapshots, with cleanup algorithms, user
  data and read-only options.
- Compare snapshots, browse and search changes, inspect file properties and
  export a grouped changelog of paths without file contents.
- Restore selected changes, undo all of them or roll back an entire Btrfs subvolume,
  adapting to the way the system mounts it. Restores are revalidated against the
  displayed comparison.
- Restore a copy to another folder without touching the current system.
- Search the snapshots by their description.
- Manage configuration settings, permissions and existing Snapper timers.
- Adaptive window layout, keyboard shortcuts, operation progress and 33 translations.
- Optional [extension for GNOME Shell](#checkpoints-extension) with the snapshots in the top bar or in the quick settings,
  and the same panel in the [system tray](docs/GUIDE.md#system-tray) of KDE Plasma, XFCE and LXDE.
- A short tour with example data the first time.

The application runs as the current user. It uses Snapper's D-Bus API for
authorized operations and Polkit authentication for operations requiring root.
See the [detailed documentation](docs/DETAILS.md) for operation safeguards,
supported functionality and limitations.

## Install

Each [release](https://github.com/jsunyermias/Checkpoints/releases/latest) has packages for x86_64:

| System | Package | Install with |
| --- | --- | --- |
| Debian 13, Ubuntu 24.04 or newer | `.deb` | `sudo apt install ./checkpoints_X.Y.Z_amd64.deb` |
| Fedora 44 | `.rpm` | `sudo dnf install ./checkpoints-X.Y.Z-1.fc44.x86_64.rpm` |
| Arch Linux | `.pkg.tar.zst` | `sudo pacman -U checkpoints-X.Y.Z-1-x86_64.pkg.tar.zst` |

The [user guide](docs/GUIDE.md) continues from here: the first configuration, taking and
comparing snapshots, getting files back, and what to do when something does not work.

## Requirements

To run it:

- GTK 4.14 or newer and libadwaita 1.5 or newer.
- Snapper with snapperd, systemd, and Polkit for administrator operations.
- `btrfs-progs` for Btrfs, or `lvm2` for thin-provisioned LVM, from the package with that name in
  the three distributions. The packages recommend them, but a minimal system may lack them.
- Python 3 at `/usr/bin/python3` for the shared administrator session. Polkit authorizes a
  private helper on the first protected action. It exits with the application.

To build it, also Rust 1.92 or newer, the development headers of GTK and libadwaita, GNU Make,
a C compiler, pkg-config and GNU Gettext:

```sh
# Fedora
sudo dnf install cargo gcc make gettext python3 gtk4-devel libadwaita-devel snapper
# Debian/Ubuntu (if its Rust is older than 1.92, use https://rustup.rs)
sudo apt install cargo build-essential pkg-config gettext python3 libgtk-4-dev libadwaita-1-dev snapper
# Arch
sudo pacman -S --needed base-devel rust gettext python gtk4 libadwaita snapper
```

## Build, test and install

Run these commands from this repository. Build as a regular user.

```sh
make check
make
sudo make install
snapper-gtk
```

This installs the app, translations, desktop files, helper and Polkit policy.
For removal use `sudo make uninstall` from the same build tree. If you change
the prefix, use the same path settings for build, installation and removal.

`make preview` builds and opens a debug version without installing anything, with its own
preferences in `.preview`. It carries its own helper, so Polkit asks for the password showing
the command. To see the message of the application instead, run
`sudo make preview-permissions` after building the preview, and again when the helper
changes. It adds a separate helper and policy, without touching the installed application;
`sudo make remove-preview-permissions` deletes them.

See [the LVM thin test environment](docs/ARCHITECTURE.md#lvm-thin-test-environment) for guest testing.

## Checkpoints Extension

An optional companion for GNOME Shell 48 to 51, in `extension/`. It puts the snapshots in the top
bar or in the quick settings: for each subvolume that is not hidden in Checkpoints it takes, explores and deletes
snapshots and runs the cleanups that are turned on, and it opens any of them in Checkpoints.
It uses the permissions of the user in Snapper (`ALLOW_USERS`) and never asks for a password.

The two are installed separately. Checkpoints does not need the extension; the extension
needs Checkpoints, of the same version or newer.

- From Checkpoints, in **About Checkpoints**: its button installs it for the user, without
  a password or downloads, and it starts working in the next session.
- Debian and derivatives with GNOME 48 to 51: the `checkpoints-extension` package,
  `sudo apt install ./checkpoints-extension_X.Y.Z_all.deb`.
- Any distribution with GNOME 48 to 51, for one user, with the `checkpoints-extension` zip of the
  release or the one that `make extension` leaves in `build/`:

```sh
gnome-extensions install checkpoints-extension-X.Y.Z.zip
# log out and in again, and then
gnome-extensions enable checkpoints@jsunyermias.github.io
```

- For every user, from the sources: `make extension && sudo make install-extension`. For
  removal use `sudo make uninstall-extension`.

Its preferences, in the Extensions application of GNOME, choose where it appears and, in the top
bar, the width and the light or dark style of its menu.

`make preview-extension` tries it in a window, without installing anything.

Its look is based on [Wisp](https://github.com/epogonii/wisp).

## System tray

For the other desktops, the same panel in the system tray, with the look of each one. Install the package of yours:

- **KDE Plasma:** `checkpoints-tray-qt`, made with Qt. It needs Qt 6.8 and KDE Frameworks 6: Debian 13 or newer, Fedora
  and Arch Linux.
- **XFCE and LXDE:** `checkpoints-tray-gtk`, made with GTK 3, as those desktops. It follows your GTK theme.

Then turn on **Show in the system tray** in the main menu of Checkpoints.

From the sources, `make tray-qt && sudo make install-tray-qt`, with CMake and the development packages of Qt 6,
KStatusNotifierItem, KWindowSystem, LayerShellQt and Wayland; or `make tray-gtk && sudo make install-tray-gtk`, with a
C compiler and those of GTK 3, JSON-GLib and gtk-layer-shell.

## Language support

English is the source language and the only language built into the
application. Other languages use external GNU Gettext catalogs. See
[TRANSLATIONS.md](TRANSLATIONS.md) for installation, translation and testing.

## Maintenance

See [architecture and manual testing](docs/ARCHITECTURE.md),
[contribution and release steps](CONTRIBUTING.md) and
[security reporting](SECURITY.md). AI coding agents have written and
maintained this project under human supervision.

## License

GPL-3.0-or-later.
