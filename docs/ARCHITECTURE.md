# Checkpoints architecture

## Process boundaries

`src/main.rs` initializes GTK, localization and the application ID
`io.github.jsunyermias.Checkpoints`. The desktop process runs as the signed-in user.
`src/related.rs` discovers installed sibling launchers. Opening another app
does not transfer the current authorization session.

The desktop process queries snapperd through D-Bus. Snapper permissions such as
`ALLOW_USERS` determine which operations are available directly. For protected
operations, `src/admin.rs` serializes access to the Python helper. Its command
validator restricts Snapper arguments and timer names. Keep paths as bytes until
display, and revalidate the comparison before restoring anything.

`src/window.rs` owns the window and list actions. `src/detail.rs` assembles the
comparison page and connects navigation, selection and actions. `src/browser.rs`
and `src/changes.rs` manage folder state and the tree. Reject stale background
results. A failed mount must clear the old listing. Check Btrfs and LVM thin
separately, especially temporary mounts and deletion while a comparison is open.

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

In a disposable guest, compare two snapshots, change folders, then restore one test file. Verify its contents and confirm that unrelated files are untouched.

Test authentication separately on a GNOME desktop with a Polkit agent. Check
cancellation, retry, a second operation in the same window and a fresh launch.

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
