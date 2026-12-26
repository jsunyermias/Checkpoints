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
  links or replacing anything, and without owners or special permissions.
- A rollback of a subvolume is planned again inside the helper right before changing anything. It never
  edits fstab or the boot loader.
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
