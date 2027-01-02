# Checkpoints architecture

[README](../README.md) · [User guide](GUIDE.md) · [Screenshots](SCREENSHOTS.md) · [Reference](DETAILS.md) · **Architecture** · [Security](../SECURITY.md) · [Translations](../TRANSLATIONS.md) · [Contributing](../CONTRIBUTING.md)

---

## Process boundaries

`src/main.rs` initializes GTK, localization and the application ID
`io.github.jsunyermias.Checkpoints`. The desktop process runs as the signed-in user.
`src/related.rs` discovers installed sibling launchers. Opening another app
does not transfer the current authorization session.

`core/` is a library with everything that is not interface. It does not depend on GTK, only on GLib and
GIO: keep it so.

The desktop process queries snapperd through D-Bus. Snapper permissions such as
`ALLOW_USERS` determine which operations are available directly. For protected
operations, `core/src/admin.rs` serializes access to the Python helper. Its command
validator restricts Snapper arguments and timer names. Keep paths as bytes until
display, and revalidate the comparison before restoring anything.

`src/window.rs` owns the window and list actions. `src/detail.rs` assembles the
comparison page and connects navigation, selection and actions. `core/src/comparison.rs`
and `core/src/changes.rs` manage folder state and the tree, and `src/restore.rs` restores. `src/multicompare.rs` is the Compare window, `src/history.rs` the
changelog and `src/props.rs` the properties of an item. Reject stale background
results. A failed mount must clear the old listing. Check Btrfs and LVM thin
separately, especially temporary mounts and deletion while a comparison is open.

[The structure](DETAILS.md#structure) lists every file.

`core/src/snapper.rs` holds the snapperd calls and `core/src/privileged.rs` runs commands and reads
their progress. Long operations report to `src/ops.rs`. The window allows one destructive
operation at a time per configuration.

## Administrator helper

The helper reads one request at a time from a private socket, its standard input and output, and ends when the
application closes it or after five minutes without use. The next request then asks for authorization again. Besides the Snapper commands and timers that `allowed` accepts,
it has these operations:

| Operation | What it does | Writes |
| --- | --- | --- |
| `props`, `xattrs`, `blocks` | Metadata, extended attributes and changed blocks of an item | no |
| `directory` | Lists a folder | no |
| `settings` | Reads a configuration | no |
| `fetch` | Reads one item inside `.snapshots/N/snapshot` | no |
| `roots` | Reads again which folders the configurations have | no |
| `plan` | Says if and how a subvolume can be rolled back, with a code of that plan | no |
| `adopt` | Creates a configuration keeping an empty mounted `.snapshots` | yes |
| `configure` | Saves settings of a configuration, if it still is the one of that subvolume | yes |
| `cleanup` | Cleans up a configuration, if it still is the one of that subvolume | yes |
| `shown` | Restores files or sets the default snapshot, if the snapshots and the subvolume are those shown | yes |
| `unconfigure` | Deletes a configuration and its snapshots, if it still is the one of that subvolume | yes |
| `swap` | Rolls back a subvolume by exchanging names, if the code is still the same | yes |
| `rollback` | The same with `snapper rollback`, for “/” in the default subvolume | yes |

Each change leaves two entries in the system journal, when it starts and when it ends. They share
`CHECKPOINTS_OPERATION_ID`, and the second one has `CHECKPOINTS_RESULT` (`done`, `failed`,
`refused`, `halfway` or `interrupted`) and the time it
took. To read them:

```sh
journalctl SYSLOG_IDENTIFIER=checkpoints-admin -o verbose
```
What snapperd allows the user to do without the helper is not recorded there yet.

`src/elsewhere.rs` restores to another folder, with the copies of `core/src/copying.rs`. The application writes the copy as the
user; the helper only reads what the user cannot, through `fetch`.

## Extension

`extension/` runs inside GNOME Shell, so it is JavaScript and shares no process with the
application. It talks to snapperd as the user, opens the application with `--config` and
`--snapshot`, and reads its list of hidden subvolumes. It never calls the helper. It uses the
texts and catalogs of the application, copied into its folder when it is packaged.
`src/companion.rs` contains its files and installs them from About. A new file in
`extension/` has to be added there too.

## Installed resources

The Makefile builds the program and prepares its helper, Polkit policy and
catalogs in a single build. Rust reads `LIBEXECDIR` and `LOCALEDIR` at compile
time. The policy template must resolve to the same executable path. The default
prefix is `/usr/local`. Packages use `/usr` and may override the helper directory.
`DESTDIR` stages files without changing those runtime paths.

The gettext domain is `snapper-gtk` in every installation. User catalogs take
precedence over the installed catalogs. The directory containing the checkout
or release archive may have any name.

## Manual verification

In a disposable guest, compare two snapshots, change folders, then restore one test
file. Verify its contents and confirm that unrelated files are untouched. Restore it
to another folder too, with and without read permission in the snapshot. Roll back an
entire subvolume and check, after restarting if it was in use, that the previous
contents are in the new snapshot.

Test authentication separately on a GNOME desktop with a Polkit agent. Check
cancellation, retry, a second operation in the same window and a fresh launch.

Try the extension with `make preview-extension`, and once installed from About in a new
session: a configuration without permission, a hidden one, and creating, deleting and
cleaning up snapshots.

## LVM thin test environment

Use a dedicated directory at `~/.cache/checkpoints-lvm-vm` or set
`CHECKPOINTS_VM_DIR`. Place a verified Fedora Cloud x86_64 image there as
`base.qcow2`. The host needs KVM, QEMU, genisoimage, SSH, Waypipe and the build
dependencies. First boot requires network access. The guest has a test account
with passwordless sudo and a Polkit rule for Checkpoints. Use disposable data.

```sh
tools/test-vm.sh create
tools/test-vm.sh start
tools/test-vm.sh deploy
tools/test-vm.sh app
tools/test-vm.sh stop
```

The guest mounts thin volumes under `/srv/ext` and `/srv/xfs`. Create a Snapper
configuration on each, take snapshots around a file change and compare them.
Use `tools/test-vm.sh ssh` for inspection. The default SSH port is 2223 on
localhost. The optional `destroy` command removes the guest disks and generated
credentials, keeping the base image.
