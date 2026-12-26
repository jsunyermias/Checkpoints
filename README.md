# Checkpoints

A GNOME-style graphical interface for [Snapper](https://snapper.io), written in
Rust with GTK 4 and libadwaita. It exposes Snapper's existing functionality
through snapperd, its command-line tools and its systemd timers. It does not
introduce a separate snapshot engine or store additional Snapper data.

[![Checkpoints — Snapshot list and cleanup policies](docs/overview.png)](docs/SCREENSHOTS.md)

[Browse all 53 screenshots by task](docs/SCREENSHOTS.md)

## Features

- Browse configurations and snapshots, including paired pre/post snapshots.
- Create, edit, clean up and delete snapshots, with cleanup algorithms, user
  data and read-only options.
- Compare snapshots, browse and search changes, inspect file properties and
  export a grouped changelog of paths without file contents.
- Restore selected changes, undo all changes or roll back any Btrfs subvolume,
  in the way the system mounts it. Restores are revalidated against the displayed comparison.
- Restore a copy to another folder without touching the current system.
- Search the snapshots by their description.
- Manage configuration settings, permissions and existing Snapper timers.
- Adaptive window layout, keyboard shortcuts, and operation progress.

The application runs as the current user. It uses Snapper's D-Bus API for
authorized operations and Polkit authentication for operations requiring root.
See the [detailed documentation](docs/DETAILS.md) for operation safeguards,
supported functionality and limitations.

## Requirements

- Rust 1.92 or newer, GTK 4.14 or newer and libadwaita 1.5 or newer (including
  development headers).
- Snapper and snapperd; Polkit for administrator operations.
- Python 3 at `/usr/bin/python3` for the shared administrator session. Polkit authorizes a
  private helper on the first protected action. It exits with the application.
- GNU Make, a C compiler, pkg-config, Python 3 and GNU Gettext for the build.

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
For a debug build use `make preview`. It carries its own helper, so Polkit asks for
the password showing the command. To see the message of the application instead, run
`sudo make preview-permissions` after building the preview, and again when the helper
changes. It adds a separate helper and policy, without touching the installed application;
`sudo make remove-preview-permissions` deletes them.

See [the LVM thin test environment](docs/ARCHITECTURE.md#lvm-thin-test-environment) for guest testing.

## Checkpoints Extension

An optional companion for GNOME Shell 48, in `extension/`. It puts the snapshots in the top
bar: for each subvolume that is not hidden in Checkpoints it takes, explores and deletes
snapshots and runs the cleanups that are turned on, and it opens any of them in Checkpoints.

The two are installed separately. Checkpoints does not need the extension; the extension
needs Checkpoints, of the same version or newer.

- From Checkpoints, in **About Checkpoints**: its button installs it for the user, without
  a password or downloads, and it starts working in the next session.
- Debian and derivatives with GNOME 48: the `checkpoints-extension` package.
- Any distribution with GNOME 48, for one user, with the `checkpoints-extension` zip of the
  release or the one that `make extension` leaves in `build/`:

```sh
gnome-extensions install checkpoints-extension-X.Y.Z.zip
# log out and in again, and then
gnome-extensions enable checkpoints@jsunyermias.github.io
```

- For every user, from the sources: `make extension && sudo make install-extension`. For
  removal use `sudo make uninstall-extension`.

`make preview-extension` tries it in a window, without installing anything.

Its look is based on [Wisp](https://github.com/epogonii/wisp).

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
