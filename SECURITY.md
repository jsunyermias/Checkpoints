# Security and privileged operations

The GTK app runs unprivileged. Polkit authorizes a separate helper for the
application session. The helper source is in src/admin_helper.py. Review changes to
the helper together with the caller and `data/*.admin.policy.in`.

- Constrain operations and arguments in the helper even if GTK validates them.
- Keep executable paths and service names under application control. Treat
  filesystem names, translated text and subprocess diagnostics as data.
- Install a matched binary, policy and helper in administrator-controlled paths.
  Rebuild as a regular user. Close old sessions after replacing the helper.
- Reading for a restore to another folder (`fetch`) is limited to regular files, folders and links
  inside `.snapshots/N/snapshot`. The application writes the copy as the user, without following
  links or replacing anything, and without owners or special permissions. The folder it creates is new
  and private until the copy ends.
- Every rollback is planned again inside the helper right before changing anything, and refused if it is not
  the plan the user saw. It never edits fstab or the boot loader. It only deletes what it created, once its
  identity is checked: if that is not possible, the new snapshot stays. The copy has a random name, by which it can be
  deleted until something is renamed. Nothing is deleted if others
  may have written to it: if the copy could be seen in its place, or through any other mount of the filesystem found when a step fails.
- During a rollback, or while deleting or changing the settings of a configuration, the helper keeps it locked in
  snapperd (`LockConfig`) over its own D-Bus connection: no other program can delete that configuration or its
  snapshots, nor use their names and numbers again. The subvolume that the user saw is checked under that lock.
  Only the snapperd process that gave the lock is called: if another takes its place, the operation stops. The
  application and the extension do the same when they delete or edit snapshots. Those of `snapper` itself
  (`rollback`, `cleanup`, `undochange`, `modify --default`, `create --command`) are the exception, as it connects by
  itself: the configuration or the snapshot is checked right before, for `undochange` and `modify --default` also in the
  helper, after the authorization and with other programs unable to delete snapshots. If snapperd is restarted during a rollback of a
  subvolume, its lock no longer covers the steps on the disk, and what is deleted is still checked by its identity.
  `LockConfig` is required: without it nothing of this is done.
- Restoring needs the exact paths. On LVM, the helper first checks that snapperd and itself see that snapshot mounted.
- Checkpoints Extension runs in GNOME Shell with the permissions of the user in snapperd. It must
  never use the helper.
- Exercise denied requests, malformed input, changed targets and cancellation
  in an isolated guest before releasing privileged changes.

## Reporting

Send a private report to the maintainer via
[GitHub security advisories](https://github.com/jsunyermias/Checkpoints/security/advisories)
when private reporting is enabled. Otherwise ask the maintainer for a private
channel without posting sensitive details. Include the version, distribution,
expected permission boundary and steps using disposable data. Remove credentials,
private paths and identifying information from logs.
