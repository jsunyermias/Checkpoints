<div align="center">

<img src="data/icons/hicolor/256x256/apps/io.github.jsunyermias.Checkpoints.png" width="112" alt="">

# Checkpoints

**Browse, compare and restore your [Snapper](http://snapper.io) snapshots.**<br>
A GNOME-style application, written in Rust with GTK 4 and libadwaita.

[![Release](https://img.shields.io/github/v/release/jsunyermias/Checkpoints?style=flat-square&color=3584e4)](https://github.com/jsunyermias/Checkpoints/releases/latest)
[![Build](https://img.shields.io/github/actions/workflow/status/jsunyermias/Checkpoints/packages.yml?branch=main&style=flat-square)](https://github.com/jsunyermias/Checkpoints/actions/workflows/packages.yml)
[![Languages](https://img.shields.io/badge/languages-35-2ec27e?style=flat-square)](TRANSLATIONS.md)
[![License](https://img.shields.io/badge/license-GPL--3.0--or--later-9141ac?style=flat-square)](LICENSE)

**[Install](#install)** · **[User guide](docs/GUIDE.md)** · [Screenshots](docs/SCREENSHOTS.md) · [Reference](docs/DETAILS.md) · [Releases](https://github.com/jsunyermias/Checkpoints/releases)

[![Snapshot list and cleanup policies](docs/overview.png)](docs/SCREENSHOTS.md)

</div>

Checkpoints puts what Snapper already does in a window: through snapperd, its commands and its systemd
timers. It is not another snapshot engine, and it stores no data of its own in Snapper.

## What it does

| | |
| --- | --- |
| **Take** | Create, edit, clean up and delete snapshots: single ones, pre/post pairs, or around a command. |
| **Look** | Browse a snapshot as a folder and search in it, or search the snapshots by their description. |
| **Compare** | See what is new, modified or deleted, with the current system or between snapshots, up to four side by side. Save the list of changes as text. |
| **Get back** | Restore single files, copy them to another folder without touching the system, or roll back an entire Btrfs subvolume. |
| **Automate** | Turn on the timeline, the cleanup and the snapshot at boot, and choose how many are kept and who can use them. |
| **From the desktop** | The snapshots in [the top bar of GNOME](#checkpoints-extension), or in [the system tray](#system-tray) of KDE Plasma, XFCE and LXDE. |

<table>
<tr>
<td width="50%"><a href="docs/screenshots/changes.png"><img src="docs/screenshots/changes.png" alt="Changed files in a folder"></a></td>
<td width="50%"><a href="docs/screenshots/changelog.png"><img src="docs/screenshots/changelog.png" alt="Changelog by operation"></a></td>
</tr>
<tr>
<td align="center"><sub>What changed in a folder</sub></td>
<td align="center"><sub>All the changes, by operation or by date</sub></td>
</tr>
</table>

It adapts to narrow windows, can be used with the keyboard, and starts with a short tour with example data.
It works with **Btrfs** subvolumes and with **thin-provisioned LVM** volumes.

> [!NOTE]
> The application runs as your user. Snapper decides what you can do, and Polkit asks for the
> password only for what needs an administrator. What you restore is checked again against the comparison that
> you saw: see [the safeguards](docs/DETAILS.md#operation-safety).

## Install

### Debian and Ubuntu

For Debian 13, Ubuntu 24.04 or newer. With its APT repository, it is updated with the rest of the system:

```sh
curl -fLO https://jsunyermias.github.io/Checkpoints/checkpoints-repository.deb
sudo apt install ./checkpoints-repository.deb
sudo apt update
sudo apt install checkpoints
```

### Other systems

Download the package for x86_64 from the [latest release](https://github.com/jsunyermias/Checkpoints/releases/latest):

| System | Install with |
| --- | --- |
| Fedora 44 | `sudo dnf install ./checkpoints-X.Y.Z-1.fc44.x86_64.rpm` |
| Arch Linux | `sudo pacman -U checkpoints-X.Y.Z-1-x86_64.pkg.tar.zst` |
| Debian, Ubuntu, without the repository | `sudo apt install ./checkpoints_X.Y.Z_amd64.deb` |

> [!TIP]
> The [user guide](docs/GUIDE.md) continues from here: the first configuration, taking and comparing
> snapshots, getting files back, and what to do when something does not work.

<details>
<summary><b>What it needs to run</b></summary>

The packages already ask for it.

- GTK 4.14 or newer and libadwaita 1.5 or newer.
- Snapper with snapperd, systemd, and Polkit for administrator operations.
- `btrfs-progs` for Btrfs, or `lvm2` for thin-provisioned LVM, from the package with that name in
  the three distributions. The packages recommend them, but a minimal system may lack them.
- Python 3 at `/usr/bin/python3` for the shared administrator session. Polkit authorizes a
  private helper on the first protected action. It exits with the application.

</details>

## Checkpoints Extension

<img src="docs/screenshots/extension.png" width="320" align="right" alt="Snapshots from the top bar">

An optional companion for **GNOME Shell 48 to 51**, in the top bar or in the quick settings. For each
subvolume it takes, explores and deletes snapshots, runs its cleanups, and opens any of them in Checkpoints.

It uses the permissions that Snapper gives to your user (`ALLOW_USERS`) and never asks for a password.

- **The easy way:** the button in **About Checkpoints** installs it for your user, without a password or
  downloads. Checkpoints then keeps it up to date.
- **Debian and derivatives:** `sudo apt install checkpoints-extension`, with the APT repository.

It starts working in the next session. It needs Checkpoints, of the same version or newer. Its preferences, in the
Extensions application of GNOME, choose where it appears, its width and its light or dark style.

Its look is based on [Wisp](https://github.com/epogonii/wisp).

<br clear="right">

<details>
<summary><b>Other ways to install it</b></summary>

On any distribution, for one user, with the `checkpoints-extension` zip of the release or the one that
`make extension` leaves in `build/`:

```sh
gnome-extensions install checkpoints-extension-X.Y.Z.zip
# log out and in again, and then
gnome-extensions enable checkpoints@jsunyermias.github.io
```

For every user, from the sources: `make extension && sudo make install-extension`. For
removal use `sudo make uninstall-extension`.

`make preview-extension` tries it in a window, without installing anything.

</details>

## System tray

The same panel for the other desktops, with the look of each one:

| Desktop | Package | Made with |
| --- | --- | --- |
| KDE Plasma | `checkpoints-tray-qt` | Qt 6.8 and KDE Frameworks 6: Debian 13 or newer, Fedora and Arch Linux |
| XFCE and LXDE | `checkpoints-tray-gtk` | GTK 3, with your theme |

Install yours and turn on **Show in the system tray** in the main menu of Checkpoints.

<details>
<summary><b>From the sources</b></summary>

- `make tray-qt && sudo make install-tray-qt`, with CMake and the development packages of Qt 6,
  KStatusNotifierItem, KWindowSystem, LayerShellQt and Wayland.
- `make tray-gtk && sudo make install-tray-gtk`, with a C compiler and the development packages of GTK 3,
  JSON-GLib and gtk-layer-shell.

</details>

## Build, test and install

It needs Rust 1.92 or newer, the development headers of GTK and libadwaita, GNU Make, a C compiler,
pkg-config and GNU Gettext:

```sh
# Fedora
sudo dnf install cargo gcc make gettext python3 gtk4-devel libadwaita-devel snapper
# Debian/Ubuntu (if its Rust is older than 1.92, use https://rustup.rs)
sudo apt install cargo build-essential pkg-config gettext python3 libgtk-4-dev libadwaita-1-dev snapper
# Arch
sudo pacman -S --needed base-devel rust gettext python gtk4 libadwaita snapper
```

Then, from this folder and as a regular user:

```sh
make check
make
sudo make install
snapper-gtk
```

This installs the app, translations, desktop files, helper and Polkit policy. For removal use
`sudo make uninstall` from the same build tree. If you change the prefix, use the same path settings for
build, installation and removal.

> [!TIP]
> `make preview` builds and opens a debug version **without installing anything**, with its own preferences
> in `.preview`.

<details>
<summary><b>The password dialog in the preview</b></summary>

The preview carries its own helper, so Polkit asks for the password showing the command. To see the message of
the application instead, run `sudo make preview-permissions` after building the preview, and again when the
helper changes. It adds a separate helper and policy, without touching the installed application;
`sudo make remove-preview-permissions` deletes them.

</details>

## Documentation

| | |
| --- | --- |
| [User guide](docs/GUIDE.md) | How to use it, step by step, and common problems |
| [Screenshots](docs/SCREENSHOTS.md) | Every window, by task |
| [Reference](docs/DETAILS.md) | What each part does, its limits and its safeguards |
| [Architecture](docs/ARCHITECTURE.md) | Processes, the administrator helper and manual testing |
| [Security](SECURITY.md) | The rules of the privileged operations, and how to report a problem |
| [Translations](TRANSLATIONS.md) | How to correct a language or add one |
| [Contributing](CONTRIBUTING.md) | Checks, packages and releases |

AI coding agents have written and maintained this project under human supervision.

## License

[GPL-3.0-or-later](LICENSE).
