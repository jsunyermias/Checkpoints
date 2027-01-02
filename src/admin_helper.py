"""Checkpoints session. Only explicit operations are accepted. Invoked with isolated Python and a private socket."""
import collections
import contextlib
import ctypes
import fcntl
import hashlib
import json
import os
import re
import secrets
import select
import socket
import stat
import struct
import subprocess
import sys
import tempfile
import time

roots = tuple(os.fsencode(r).rstrip(b"/") + b"/" for r in sys.argv[1:] if r.startswith("/"))
flags = os.O_PATH | os.O_DIRECTORY | os.O_NOFOLLOW
kinds = {
    stat.S_IFDIR: "directory", stat.S_IFREG: "regular file", stat.S_IFLNK: "symbolic link",
    stat.S_IFSOCK: "socket", stat.S_IFIFO: "fifo", stat.S_IFCHR: "device", stat.S_IFBLK: "device",
}


def directory(path):
    if not path.startswith(b"/") or not (path.rstrip(b"/") + b"/").startswith(roots):
        raise ValueError("Invalid directory")
    fd = os.open(b"/", flags)
    try:
        for component in path.split(b"/"):
            if not component:
                continue
            if component in (b".", b".."):
                raise ValueError("Invalid directory")
            child = os.open(component, flags, dir_fd=fd)
            os.close(fd)
            fd = child
        reader = os.open(b".", os.O_RDONLY | os.O_DIRECTORY, dir_fd=fd)
        try:
            with os.scandir(reader) as entries:
                for entry in entries:
                    kind = b"d" if entry.is_dir(follow_symlinks=False) else (
                        b"f" if entry.is_file(follow_symlinks=False) else b"o")
                    yield kind + os.fsencode(entry.name)
        finally:
            os.close(reader)
    finally:
        os.close(fd)


@contextlib.contextmanager
def pinned(path):
    """The parent directory (as a descriptor) and the name of a path inside the roots."""
    parts = [p for p in path.split(b"/") if p]
    if (not path.startswith(b"/") or not (path.rstrip(b"/") + b"/").startswith(roots)
            or b".." in parts or b"." in parts):
        raise ValueError("Invalid path")
    # Pin each parent directory without following links into another tree.
    fd = os.open(b"/", flags)
    try:
        for component in parts[:-1]:
            child = os.open(component, flags, dir_fd=fd)
            os.close(fd)
            fd = child
        yield fd, parts[-1] if parts else b"."
    finally:
        os.close(fd)


def lookup(path):
    with pinned(path) as (fd, name):
        m = os.stat(name, dir_fd=fd, follow_symlinks=False)
        kind = kinds.get(stat.S_IFMT(m.st_mode), "other")
        link = "LINK\t" + os.readlink(name, dir_fd=fd).hex() if stat.S_ISLNK(m.st_mode) else "NOLINK"
        return (f"{kind}\t{m.st_size}\t{stat.S_IMODE(m.st_mode):o}\t{m.st_uid}\t{m.st_gid}"
                f"\t{m.st_mtime_ns // 1000000000}\n{link}")


def attributes(path):
    """Extended attributes of the item itself: name, NUL, value."""
    with pinned(path) as (fd, name):
        item = b"/proc/self/fd/%d/%s" % (fd, name)
        for key in sorted(os.listxattr(item, follow_symlinks=False)):
            yield os.fsencode(key) + b"\0" + os.getxattr(item, key, follow_symlinks=False)


BLOCK = 4096
SLICE = 8192  # pieces compared per request (at most 32 MiB), so that the application can stop
FIEMAP = 0xC020660B
BTRFS_FS_INFO = 0x8400941F
# Extents whose address does not identify the data: unknown, not written yet, encoded, inline...
VAGUE = 0x2 | 0x4 | 0x8 | 0x80 | 0x100 | 0x200 | 0x400


@contextlib.contextmanager
def regular(path):
    with pinned(path) as (fd, name):
        # Without blocking on a pipe that took the place of the file
        file = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=fd)
    try:
        if not stat.S_ISREG(os.fstat(file).st_mode):
            raise ValueError("Not a regular file")
        yield file
    finally:
        os.close(file)


def fetch(path):
    """An item of a snapshot, to be copied by the application: kind, permissions and date, and then
    the contents of a file or the target of a link."""
    if not any(path.startswith(r) and re.match(rb"\.snapshots/[0-9]+/snapshot(/|$)", path[len(r):]) for r in roots):
        raise ValueError("Not in a snapshot")
    with pinned(path) as (fd, name):
        info = os.stat(name, dir_fd=fd, follow_symlinks=False)
        link = os.readlink(name, dir_fd=fd) if stat.S_ISLNK(info.st_mode) else None
    kind = {stat.S_IFDIR: b"d", stat.S_IFREG: b"f", stat.S_IFLNK: b"l"}.get(stat.S_IFMT(info.st_mode))
    if not kind:
        raise ValueError("Only files, folders and links are copied")
    header = b"%s %o %d" % (kind, stat.S_IMODE(info.st_mode), info.st_mtime_ns // 1000000000)
    if kind != b"f":
        yield header
    if link is not None:
        yield link
    if kind == b"f":
        with regular(path) as file:
            yield header
            offset = 0
            while chunk := os.pread(file, 1 << 16, offset):
                yield chunk
                offset += len(chunk)


def filesystem(file):
    info = bytearray(1024)
    fcntl.ioctl(file, BTRFS_FS_INFO, info)
    return bytes(info[16:32])


def addresses(file, first, count):
    """Where each block is on the disk: {block: address}."""
    out, start, end = {}, first * BLOCK, (first + count) * BLOCK
    while start < end:
        data = bytearray(struct.pack("=QQIIII", start, end - start, 1, 0, 256, 0) + bytes(56 * 256))
        fcntl.ioctl(file, FIEMAP, data)
        found = struct.unpack_from("=I", data, 20)[0]
        for i in range(found):
            logical, physical, length = struct.unpack_from("=QQQ", data, 32 + 56 * i)
            kind = struct.unpack_from("=I", data, 32 + 56 * i + 40)[0]
            if not kind & VAGUE and logical % BLOCK == 0:
                for block in range(max(logical // BLOCK, first), min((logical + length) // BLOCK, first + count)):
                    out[block] = physical + block * BLOCK - logical
            start = logical + length
        if not found or kind & 1:  # nothing left, or the last one
            break
    return out


def read(file, offset, length):
    data = b""
    while len(data) < length:
        chunk = os.pread(file, length - len(data), offset + len(data))
        if not chunk:
            break
        data += chunk
    return data


def piece(size):
    """Bytes of each piece compared in a file of that size: from one to a block, the smallest that
    makes at most 16384 pieces."""
    length = 1
    while length < BLOCK and length * 16384 < size:
        length *= 2
    return length


def changed_blocks(old, new, first):
    """Size of the longest file, bytes of each piece (8 bytes each), which files they were (`version`)
    and a bit per piece, from piece `first`: whether it differs."""
    with regular(old) as a, regular(new) as b:
        versions = version(a) + version(b)
        sizes = os.fstat(a).st_size, os.fstat(b).st_size
        unit = piece(max(sizes))
        count = max(0, min(SLICE, (max(sizes) + unit - 1) // unit - first))
        shared = set()
        try:
            # On Btrfs, the blocks that both versions share on the disk need not be read
            if count and filesystem(a) == filesystem(b):
                start = first * unit // BLOCK
                blocks = ((first + count) * unit + BLOCK - 1) // BLOCK - start
                x, y = addresses(a, start, blocks), addresses(b, start, blocks)
                whole = min(sizes) // BLOCK
                shared = {block for block, where in x.items() if block < whole and y.get(block) == where}
        except OSError:
            pass
        bits = bytearray((count + 7) // 8)
        step = max(256, (1 << 16) // unit)
        for start in range(first, first + count, step):
            pieces = [n for n in range(start, min(start + step, first + count)) if n * unit // BLOCK not in shared]
            if not pieces:
                continue
            base, length = pieces[0], (pieces[-1] + 1 - pieces[0]) * unit
            x, y = read(a, base * unit, length), read(b, base * unit, length)
            if x == y:
                continue
            for n in pieces:
                at = (n - base) * unit
                if x[at:at + unit] != y[at:at + unit]:
                    bits[(n - first) // 8] |= 1 << (n - first) % 8
        if version(a) + version(b) != versions:
            raise Refused("changed")
        return struct.pack("<QQ", max(sizes), unit) + versions + bits


def version(fd):
    """40 bytes that change if the file is written or replaced by another one."""
    s = os.fstat(fd)
    return struct.pack("<QQQqq", s.st_dev, s.st_ino, s.st_size, s.st_mtime_ns, s.st_ctime_ns)


KEYS = set(b"""
TIMELINE_CREATE TIMELINE_CLEANUP TIMELINE_LIMIT_HOURLY TIMELINE_LIMIT_DAILY
TIMELINE_LIMIT_WEEKLY TIMELINE_LIMIT_MONTHLY TIMELINE_LIMIT_QUARTERLY
TIMELINE_LIMIT_YEARLY TIMELINE_MIN_AGE NUMBER_CLEANUP NUMBER_LIMIT
NUMBER_LIMIT_IMPORTANT NUMBER_MIN_AGE EMPTY_PRE_POST_CLEANUP
EMPTY_PRE_POST_MIN_AGE SPACE_LIMIT FREE_LIMIT ALLOW_USERS ALLOW_GROUPS SYNC_ACL
BACKGROUND_COMPARISON COMPRESSION
""".split())


def absolute(path):
    return path.startswith(b"/") and b".." not in path.split(b"/") and b"\0" not in path


NAME = rb"[A-Za-z0-9_][A-Za-z0-9_.-]*"
CLEANUPS = (b"number", b"timeline", b"empty-pre-post")


def options(params, checks):
    """Takes the leading `--option value` pairs, each at most once. None if one is not valid."""
    seen = set()
    while params and params[0] in checks:
        if len(params) < 2 or params[0] in seen or not checks[params[0]](params[1]):
            return None
        seen.add(params[0])
        params = params[2:]
    return params


def text(value):
    return b"\n" not in value and b"\r" not in value


def allowed(args):
    if not args or any(b"\0" in a for a in args):
        return False
    if args[0] == b"systemctl":
        if len(args) != 4 or args[2] != b"--now":
            return (len(args) == 4 and args[1:3] == [b"start", b"--no-block"]
                    and args[3] in (b"snapper-timeline.service", b"snapper-cleanup.service"))
        return args[1] in (b"enable", b"disable") and args[3] in (
            b"snapper-timeline.timer", b"snapper-cleanup.timer", b"snapper-boot.timer")
    if args[0] != b"snapper":
        return False
    verbose = args[1:2] == [b"-v"]
    rest = args[2:] if verbose else args[1:]
    if len(rest) < 3 or rest[0] != b"-c" or not re.fullmatch(NAME, rest[1]):
        return False
    op, params = rest[2], rest[3:]
    if verbose:
        # Without paths snapper would undo everything, also what the user has not seen
        return (op == b"undochange" and len(params) > 1
                and bool(re.fullmatch(rb"[1-9][0-9]*\.\.[0-9]+", params[0]))
                and all(absolute(p) for p in params[1:]))
    if op == b"create-config":
        # The name of a template, never a path
        if params[:1] != [b"-t"]:
            return False
        params = options(params, {
            b"-t": lambda v: re.fullmatch(rb"[A-Za-z0-9_][A-Za-z0-9_.-]*", v),
            b"--fstype": lambda v: v in (b"lvm(ext4)", b"lvm(xfs)")})
        return params is not None and len(params) == 1 and absolute(params[0])
    if op == b"modify":
        return len(params) == 2 and params[0] == b"--default" and bool(re.fullmatch(rb"[1-9][0-9]*", params[1]))
    if op == b"cleanup":
        params = options(params, {
            b"--path": absolute, b"--free-space": lambda v: re.fullmatch(rb"[1-9][0-9]*GiB", v)})
        return params is not None and len(params) == 1 and params[0] in CLEANUPS + (b"all",)
    return False


def execute(args, use_list, config=None):
    if not allowed(args):
        raise ValueError("Invalid request")
    if args[1:2] == [b"-v"]:
        # Snapper goes on if it cannot read a snapshot, and deletes the new files all the same
        old, new = args[5].split(b"..")
        readable(config or known(args[3]), old, new)
    return stream(args, use_list)


def stream(args, use_list=False):
    cmd = [b"/usr/bin/" + args[0], *args[1:]]
    with tempfile.TemporaryFile() as errors, tempfile.TemporaryDirectory() as work:
        if use_list:
            if args[1] != b"-v" or len(args) < 7 or any(b"\n" in p for p in args[6:]):
                raise ValueError("Invalid restore list")
            # Only the helper creates and opens privileged input files.
            path = os.fsencode(work) + b"/paths"
            with open(path, "xb") as f:
                for p in args[6:]:
                    f.write(p + b"\n")
            cmd = cmd[:5] + [b"-i", path, args[5]]
        with subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                              stderr=errors, cwd="/", env={"PATH": "/usr/sbin:/usr/bin", "LC_ALL": "C"}) as proc:
            for line in proc.stdout:
                print("OUT " + line.removesuffix(b"\n").hex(), flush=True)
            result = proc.wait()
        errors.seek(0)
        detail = errors.read(1 << 22).strip()
        if errors.read(1):
            detail += b"\n[...]"
        if result and not detail:
            detail = f"{os.fsdecode(args[0])}: {result}".encode()
        return result, detail


def unescape(field):
    """A field of mountinfo or fstab: spaces and the like are octal."""
    return re.sub(rb"\\([0-7]{3})", lambda m: bytes([int(m[1], 8) & 255]), field)


def mounted_subvolume(target):
    """Whether a Btrfs subvolume, and nothing else, is mounted there, also after restarting."""
    with open("/proc/self/mountinfo", "rb") as f:
        here = [m for m in map(bytes.split, f) if unescape(m[4]) == target]
    with open("/etc/fstab", "rb") as f:
        listed = [e for e in map(bytes.split, f) if len(e) > 3 and not e[0].startswith(b"#") and unescape(e[1]) == target]
    if len(listed) != 1 or len(here) != 1 or os.lstat(target).st_ino != 256:
        return False
    kind, source = here[0][here[0].index(b"-") + 1:][:2]
    disk = disk_of(unescape(source))
    given = dict(o.partition(b"=")[::2] for o in unescape(listed[0][3]).split(b","))
    # Btrfs only takes snapshots within the same filesystem
    if mount_of(os.path.dirname(target), list(mounts())).device != here[0][2]:
        return False
    if (kind != b"btrfs" or b"ro" in here[0][5].split(b",") + here[0][-1].split(b",")
            or listed[0][2] not in (b"btrfs", b"auto") or b"noauto" in given or b"ro" in given
            or disk is None or disk_of(unescape(listed[0][0])) != disk):
        return False
    # Without any of them, it is the default one, which may change
    return (not given.keys().isdisjoint((b"subvol", b"subvolid"))
            and (b"subvolid" not in given or given[b"subvolid"] == identity(target))
            and (b"subvol" not in given or given[b"subvol"].strip(b"/") == unescape(here[0][3]).strip(b"/")))


def command(*args, output=subprocess.DEVNULL, cwd="/"):
    done = subprocess.run(args, stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.PIPE,
                          cwd=cwd, env={"PATH": "/usr/sbin:/usr/bin", "LC_ALL": "C"})
    if done.returncode:
        raise OSError(os.fsdecode(done.stderr.strip()) or f"{os.fsdecode(args[0])}: {done.returncode}")
    return done.stdout


def settings(name):
    """The settings of a configuration that the user may not read: key, NUL, value."""
    if not re.fullmatch(NAME, name):
        raise ValueError("Invalid request")
    values = json.loads(command(b"/usr/bin/snapper", b"--jsonout", b"-c", name, b"get-config", output=subprocess.PIPE))
    for key, value in values.items():
        yield f"{key}\0{value}".encode(errors="surrogateescape")


class Refused(ValueError):
    """Not possible here: a reason the application knows, and what it is about."""

    def __bytes__(self):
        return b"\0".join(a if isinstance(a, bytes) else str(a).encode(errors="replace") for a in ("refused", *self.args))


def volume(device):
    """The name of a logical volume, from the major:minor of what is mounted."""
    with open(b"/sys/dev/block/" + device + b"/dm/name", "rb") as f:
        return f.read().strip()


def known(name):
    """The same, to look them up."""
    return dict(e.partition(b"\0")[::2] for e in settings(name))


def readable(config, *numbers):
    """On LVM snapshots are mounted to be read. Refused if this process does not see the right ones."""
    if not config.get(b"FSTYPE", b"").startswith(b"lvm("):
        return
    path, table = config[b"SUBVOLUME"], list(mounts())
    for number in numbers:
        if number == b"0":
            continue
        target = path.rstrip(b"/") + b"/.snapshots/" + number + b"/snapshot"
        there = [m for m in table if m.target == target]
        if not there:
            raise Refused("unseen")
        try:
            # All of it, not one of its folders
            right = not there[-1].root and (
                volume(there[-1].device) == volume(mount_of(path, table).device) + b"--snapshot" + number)
        except OSError:
            right = False
        if not right:
            raise Refused("unmounted", number)


def configured():
    """The subvolumes of every configuration, as snapper knows them now."""
    listed = json.loads(command(b"/usr/bin/snapper", b"--jsonout", b"list-configs", output=subprocess.PIPE))
    paths = [os.fsencode(c["subvolume"]) for c in listed["configs"]]
    return tuple(p.rstrip(b"/") + b"/" for p in paths if absolute(p))


def adopt(name, template, path):
    """create-config where an empty subvolume is already mounted on .snapshots.

    Snapper only accepts creating that subvolume itself. The mounted one is kept under
    another folder meanwhile and always put back. Only empty folders are removed (rmdir).
    """
    args = [b"snapper", b"-c", name, b"create-config", b"-t", template, path]
    if not allowed(args) or os.path.realpath(path) != path:
        raise ValueError("Invalid request")
    target = path.rstrip(b"/") + b"/.snapshots"
    if not mounted_subvolume(target) or os.listdir(target):
        raise ValueError(os.fsdecode(target) + " is not an empty subvolume mounted from fstab")
    keep = os.fsencode(tempfile.mkdtemp(prefix="checkpoints-"))
    try:
        command(b"/usr/bin/mount", b"--bind", target, keep)
        try:
            command(b"/usr/bin/umount", target)
            try:
                os.rmdir(target)
                result, detail = execute(args, False)
                if not result:
                    # If it cannot be removed, it just stays hidden below the mounted one
                    with contextlib.suppress(OSError):
                        os.rmdir(target)
            finally:
                if not os.path.isdir(target):
                    os.mkdir(target, 0o750)
                command(b"/usr/bin/mount", b"--bind", keep, target)
        finally:
            command(b"/usr/bin/umount", keep)
    finally:
        with contextlib.suppress(OSError):
            os.rmdir(keep)
    if not result:
        # The same as snapper does with the one it creates
        os.chmod(target, stat.S_IMODE(os.stat(target).st_mode) & ~0o027)
    return result, detail


@contextlib.contextmanager
def snapperd():
    """To call its methods over D-Bus, with texts, lists of numbers and dictionaries of texts, always as the same client.

    And always to the same process: another that took its place would not know what this one has locked."""
    with socket.socket(socket.AF_UNIX) as link:
        link.connect("/run/dbus/system_bus_socket")
        with link.makefile("rb") as answers:
            def pad(data, to):
                return data + bytes(-len(data) % to)

            process = []

            def call(method, *args, to=b"org.opensuse.Snapper", path=b"/org/opensuse/Snapper"):
                body, kinds = b"", b""
                for arg in args:
                    if isinstance(arg, bytes):
                        kinds += b"s"
                        body = pad(body, 4) + struct.pack("<I", len(arg)) + arg + b"\0"
                    elif isinstance(arg, dict):
                        kinds += b"a{ss}"
                        items = b""
                        for pair in arg.items():
                            items = pad(items, 8)
                            for each in pair:
                                items = pad(items, 4) + struct.pack("<I", len(each)) + each + b"\0"
                        body = pad(pad(body, 4) + struct.pack("<I", len(items)), 8) + items
                    else:
                        kinds += b"au"
                        body = pad(body, 4) + struct.pack(f"<I{len(arg)}I", 4 * len(arg), *arg)
                fields = b""
                for code, kind, value in ((1, b"o", path), (2, b"s", to), (3, b"s", method.encode()),
                                          (6, b"s", process[0] if process and path == b"/org/opensuse/Snapper" else to)):
                    fields = pad(fields, 8) + bytes([code, 1]) + kind + b"\0" + struct.pack("<I", len(value)) + value + b"\0"
                if kinds:
                    fields = pad(fields, 8) + b"\x08\x01g\0" + bytes([len(kinds)]) + kinds + b"\0"
                link.sendall(struct.pack("<4sIII", b"l\1\0\1", len(body), 1, len(fields)) + pad(fields, 8) + body)
                while True:
                    head = answers.read(16)
                    if len(head) < 16:
                        raise OSError("D-Bus: disconnected")
                    order = "<" if head[:1] == b"l" else ">"
                    size, _, about = struct.unpack(order + "III", head[4:])
                    about, body = answers.read(about + -about % 8), answers.read(size)
                    sender = re.search(rb"\x07\x01s\0.{4}(:[0-9.]+)\0", about, re.S)
                    if head[1] in (2, 3) and sender:
                        process[:] = process or [sender[1]]
                    if head[1] == 2:  # answered: there is only one call at a time
                        return
                    if head[1] == 3:
                        name = re.search(rb"\x04\x01s\0.{4}([A-Za-z0-9_.]+)\0", about, re.S)[1].decode()
                        said = body[4:].partition(b"\0")[0].decode(errors="replace")
                        raise SnapperError(name, said)

            link.sendall(b"\0AUTH EXTERNAL " + str(os.getuid()).encode().hex().encode() + b"\r\n")
            if not answers.readline().startswith(b"OK "):
                raise OSError("D-Bus: not accepted")
            link.sendall(b"BEGIN\r\n")
            call("Hello", to=b"org.freedesktop.DBus", path=b"/org/freedesktop/DBus")
            yield call


class SnapperError(OSError):
    def __str__(self):
        return ": ".join(a for a in self.args if a)


@contextlib.contextmanager
def locked(name):
    """`snapperd`, while no other client can delete that configuration nor its snapshots, and so
    neither use their names and numbers again. Creating and editing go on."""
    if not re.fullmatch(NAME, name):
        raise ValueError("Invalid request")
    with snapperd() as call:
        call("LockConfig", name)
        try:
            yield call
        finally:
            with contextlib.suppress(OSError):  # disconnecting releases it too, but maybe a bit later
                call("UnlockConfig", name)


def configure(name, subvolume, *changes):
    """set-config, only if the configuration still is the one of `subvolume`."""
    if not changes or not all(b"=" in x and x.partition(b"=")[0] in KEYS and not any(c in x for c in b"\n\r\0") for x in changes):
        raise ValueError("Invalid request")
    def wire(value):  # as snapperd expects the bytes that are not UTF-8
        return value.replace(b"\\", b"\\\\").decode(errors="backslashreplace").encode()

    with locked(name) as call:
        if b"SUBVOLUME\0" + subvolume not in settings(name):
            raise Refused("changed")
        call("SetConfig", name, {key: wire(value) for key, _, value in (c.partition(b"=") for c in changes)})
    return 0, b""


def cleanup(subvolume, *args):
    """`snapper cleanup`, only if the configuration still is the one of `subvolume`. Snapper's own client does
    it, so it cannot be locked meanwhile."""
    args = list(args)
    if args[3:4] != [b"cleanup"] or not allowed(args):
        raise ValueError("Invalid request")
    if b"SUBVOLUME\0" + subvolume not in settings(args[2]):
        raise Refused("changed")
    return stream(args)


def shown(kind, subvolume, dates, *args):
    """`undochange` or `modify --default`, only with the snapshots that the user saw: `dates` has one
    “number=date” for each. What was checked before asking for the password may not be so anymore."""
    args = list(args)
    if not allowed(args) or not checked(args) or kind not in (b"run", b"list"):
        raise ValueError("Invalid request")
    undo = args[1] == b"-v"
    name, numbers = (args[3], args[5].split(b"..")) if undo else (args[2], [args[5]])
    dates = dict(d.split(b"=") for d in dates.split(b" "))
    if set(dates) != set(numbers) - {b"0"}:
        raise ValueError("Invalid request")
    with locked(name):
        config = known(name)
        if (config.get(b"SUBVOLUME") != subvolume
                or any(taken(subvolume, number) != date for number, date in dates.items())):
            raise Refused("changed")
        return execute(args, kind == b"list", config)


def checked(args):
    """What is only done through `shown` or `cleanup`."""
    return args[1:2] == [b"-v"] or args[3:4] == [b"modify"]


def taken(subvolume, number):
    """When a snapshot was taken (time_t), or None."""
    import calendar
    try:
        with open(subvolume.rstrip(b"/") + b"/.snapshots/" + number + b"/info.xml", "rb") as f:
            date = re.search(rb"<date>([-0-9]+ [0-9:]+)</date>", f.read(1 << 20))
        return str(calendar.timegm(time.strptime(date[1].decode(), "%Y-%m-%d %H:%M:%S"))).encode()
    except (OSError, TypeError, ValueError):
        return None


def unconfigure(name, subvolume):
    """delete-config, only if it still is the one of `subvolume`."""
    with locked(name) as call:
        if b"SUBVOLUME\0" + subvolume not in settings(name):
            raise Refused("changed")
        call("DeleteConfig", name)
    return 0, b""


# ── Rollback of any subvolume ──
#
# `snapper rollback` only changes the default subvolume, which counts only for "/" and only if the
# system starts from it. Where a subvolume is found by its name, a writable copy of the snapshot
# takes that name instead. The system settings (boot loader, fstab) are read, never changed: if
# they do not lead to the new one after restarting, the rollback is refused.

Mount = collections.namedtuple("Mount", "device root target kind source id", defaults=(b"",))
Plan = collections.namedtuple("Plan", "path mount inside nested own held snapshots restart notes token chosen")


def mounts():
    with open("/proc/self/mountinfo", "rb") as f:
        for m in map(bytes.split, f):
            kind, source = m[m.index(b"-") + 1:][:2]
            yield Mount(m[2], unescape(m[3]).strip(b"/"), unescape(m[4]), kind, unescape(source), m[0])


def below(path, parent):
    return not parent.strip(b"/") or (path.strip(b"/") + b"/").startswith(parent.strip(b"/") + b"/")


def mount_of(path, table):
    over = [m for m in table if below(path, m.target)]
    longest = max(len(m.target) for m in over)
    return [m for m in over if len(m.target) == longest][-1]


def inside(path, mount):
    """The path from the top of the filesystem."""
    return b"/".join(filter(None, (mount.root, path[len(mount.target):].strip(b"/"))))


def disk_of(source):
    """The UUID of the mounted Btrfs filesystem that a device, or an entry of fstab, is part of."""
    tag, _, value = source.partition(b"=")
    folder = {b"UUID": b"uuid", b"LABEL": b"label", b"PARTUUID": b"partuuid", b"PARTLABEL": b"partlabel"}.get(tag)
    value = value.strip(b'"')
    if folder == b"uuid":
        return value.lower()
    if folder:
        # udev escapes them in the names of the links
        value = re.sub(rb"[^A-Za-z0-9#+.:=@_\x80-\xff-]", lambda m: b"\\x%02x" % m[0][0], value)
        source = b"/dev/disk/by-" + folder + b"/" + value
    if not source.startswith(b"/dev/") or not os.path.exists(source):
        return None
    name = os.path.basename(os.path.realpath(source))
    for uuid in os.listdir(b"/sys/fs/btrfs"):
        if os.path.exists(b"/sys/fs/btrfs/" + uuid + b"/devices/" + name):
            return uuid.lower()
    return None


def starts_from_default(path, mount, name):
    """Whether what is mounted after restarting is Btrfs's default. Refused if it is not `name` either."""
    if path != mount.target:
        return False  # a folder of another subvolume: only its name counts
    if path == b"/":
        with open("/proc/cmdline", "rb") as f:
            given = b",".join(w.partition(b"=")[2] for w in f.read().split() if w.startswith(b"rootflags="))
    else:
        with open("/etc/fstab", "rb") as f:
            entries = [e for e in map(bytes.split, f) if len(e) > 3 and not e[0].startswith(b"#")
                       and (unescape(e[1]).rstrip(b"/") or b"/") == path]
        # The same name in another disk is another subvolume
        if len(entries) != 1 or entries[0][2] not in (b"btrfs", b"auto"):
            raise Refused("fixed")
        here = disk_of(mount.source)
        if here is None or disk_of(unescape(entries[0][0])) != here:
            raise Refused("fixed")
        given = unescape(entries[0][3])
    given = dict(o.partition(b"=")[::2] for o in given.split(b","))
    if path == b"/" and b"subvol" not in given and b"subvolid" not in given:
        return True
    if b"subvolid" in given or not given.get(b"subvol", b"").strip(b"/"):
        raise Refused("fixed")
    if given[b"subvol"].strip(b"/") != name:
        raise Refused("pending")
    return False


@contextlib.contextmanager
def whole(mount):
    """The filesystem from its top, mounted only meanwhile."""
    top = os.fsencode(tempfile.mkdtemp(prefix="checkpoints-", dir="/run"))
    try:
        command(b"/usr/bin/mount", b"-t", b"btrfs", b"-o", b"subvolid=5", mount.source, top)
        try:
            yield top
        finally:
            # What has been done stands: at worst it is unmounted when nothing uses it
            with contextlib.suppress(OSError):
                command(b"/usr/bin/umount", b"-l", top)
    finally:
        with contextlib.suppress(OSError):
            os.rmdir(top)


@contextlib.contextmanager
def parent(base, path):
    """The folder of `path` within `base`, without following links, and the name in it."""
    *folders, name = path.split(b"/")
    fd = os.open(base, flags)
    try:
        for folder in folders:
            child = os.open(folder, flags, dir_fd=fd)
            os.close(fd)
            fd = child
        yield fd, name
    finally:
        os.close(fd)


def has_place(base, path):
    """Whether a subvolume can go there: nothing, or an empty folder, in a folder that exists."""
    try:
        with parent(base, path) as (fd, name):
            try:
                folder = os.open(name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=fd)
            except FileNotFoundError:
                return True
            try:
                return not os.listdir(folder)
            finally:
                os.close(folder)
    except OSError:
        return False


def natural(version):
    return [(int(n), t) for n, t in re.findall(rb"([0-9]+)([^0-9]*)", version)]


def kernels(root, table, snapshot):
    """What to know about /boot if it is not part of the snapshot."""
    modules = b"/usr/lib/modules/"
    if mount_of(b"/boot", table) == root or mount_of(modules[:-1], table) != root:
        return []
    # Some distributions name the kernel after its package, not its version
    versions = {}
    for version in map(os.fsencode, os.listdir("/usr/lib/modules") if os.path.isdir(modules) else ()):
        versions[version] = version
        with contextlib.suppress(OSError):
            with open(modules + version + b"/pkgbase", "rb") as f:
                versions[f.read().strip()] = version
    names = [n.removeprefix(b"vmlinuz-") for n in map(os.fsencode, os.listdir("/boot")) if n.startswith(b"vmlinuz-")]
    current = sorted({versions[n] for n in names if n in versions}, key=natural)
    usable = [v for v in current if os.path.isdir(snapshot + modules + v)]
    if current and not usable:
        raise Refused("kernel", current[-1])
    if not current:
        return [(b"boot",), (b"unknown",)]
    return [(b"boot",)] + ([(b"kernel", usable[-1])] if usable[-1] != current[-1] else [])


def identity(path):
    """The number of a subvolume, which stays when its name changes."""
    return command(b"/usr/bin/btrfs", b"inspect-internal", b"rootid", path, output=subprocess.PIPE).strip()


def fingerprint(*what):
    """What the user agrees to. If it is not the same later, it has to be asked again."""
    return hashlib.sha256(repr(what).encode()).hexdigest().encode()


def prepare(name, number, top, path, table):
    mount = mount_of(path, table)
    here = inside(path, mount)
    snapshots = mount_of(path.rstrip(b"/") + b"/.snapshots", table)
    if snapshots.device != mount.device:
        raise Refused("unsupported")
    snapshots = inside(path.rstrip(b"/") + b"/.snapshots", snapshots)
    source = top + b"/" + snapshots + b"/" + number + b"/snapshot"
    if os.lstat(source).st_ino != 256 or os.lstat(top + b"/" + here).st_ino != 256:
        raise Refused("unsupported")
    listed = command(b"/usr/bin/btrfs", b"subvolume", b"list", b"-o", top + b"/" + here, output=subprocess.PIPE)
    nested = [line.partition(b" path ")[2] for line in listed.splitlines()]
    if not all(below(n, here) and os.lstat(top + b"/" + n).st_ino == 256 for n in nested):
        raise Refused("unsupported")
    nested = [n[len(here) + 1:] for n in nested]
    base = path.rstrip(b"/") + b"/"
    under = [m for m in table if m.target != path and below(m.target, path)]
    # Mounted over themselves, as the kernel does not let them be renamed (see `apart`)
    held = [n for n in nested if any(m.target == base + n for m in under)]
    above = mount_of(os.path.dirname(path), table)
    own = path == mount.target != b"/" and above.device == mount.device and inside(path, above) == here
    # What is mounted on something that moves would be lost of sight, except if it can be shown again
    shown = {base + n: here + b"/" + n for n in held} if path == mount.target else {}
    busy = [m.target for m in under
            if (path != mount.target or own or any(below(m.target, base + n) for n in nested))
            and not (m.target in shown and m.device == mount.device and m.root == shown[m.target])]
    if busy:
        raise Refused("mounted", *busy)
    lost = [n for n in nested if b"," in n or not has_place(source, n)
            or command(b"/usr/bin/btrfs", b"property", b"get", b"-ts", top + b"/" + here + b"/" + n, b"ro",
                       output=subprocess.PIPE).strip() != b"ro=false"]
    if lost:
        raise Refused("nested", *(path.rstrip(b"/") + b"/" + n for n in lost))
    restart = path == b"/" or path == mount.target and any(
        m is not mount and m.device == mount.device and below(m.root, here)
        and not any(below(m.root, here + b"/" + n) for n in nested) for m in table)
    notes = kernels(mount, table, source) if path == b"/" else []
    inner = sorted((n, identity(top + b"/" + here + b"/" + n)) for n in nested)
    chosen = identity(source)
    token = fingerprint("swap", path, disk_of(mount.source), here, inner, own, sorted(held), snapshots,
                        restart, notes, chosen, identity(top + b"/" + here))
    return Plan(path, mount, here, nested, own, held, snapshots, restart, notes, token, chosen)


def prepare_native(number, path, mount, table):
    """`snapper rollback`, only where it does what is announced: from a writable snapshot, to a copy."""
    snapshots = path.rstrip(b"/") + b"/.snapshots/"
    source = snapshots + number + b"/snapshot"
    btrfs = b"/usr/bin/btrfs"
    default = command(btrfs, b"subvolume", b"get-default", path, output=subprocess.PIPE).strip()
    found = re.search(rb"/([1-9][0-9]*)/snapshot$", default)
    if path != b"/" or not found or os.lstat(source).st_ino != 256:
        raise Refused("unsupported")
    current = snapshots + found[1] + b"/snapshot"
    # Read-only systems go back in another way, without copies
    # The rest of the answer changes with every write
    started = default.split()[1]
    if (identity(current) != started
            or command(btrfs, b"property", b"get", b"-ts", current, b"ro", output=subprocess.PIPE).strip() != b"ro=false"):
        raise Refused("unsupported")
    if identity(path) != started:  # it was changed since the system started
        raise Refused("pending")
    notes = kernels(mount, table, source)
    chosen = identity(source)
    token = fingerprint("snapper", disk_of(mount.source), started, notes, chosen)
    return Plan(path, mount, None, [], False, [], None, True, notes, token, chosen)


@contextlib.contextmanager
def rollback_plan(name, number):
    """What a rollback would do, with the filesystem mounted meanwhile. Without it: `snapper rollback`."""
    if not re.fullmatch(NAME, name) or not re.fullmatch(rb"[1-9][0-9]*", number):
        raise ValueError("Invalid request")
    path = next((v for k, _, v in (e.partition(b"\0") for e in settings(name)) if k == b"SUBVOLUME"), b"")
    if not absolute(path) or os.path.realpath(path) != path:
        raise Refused("unsupported")
    table = list(mounts())
    mount = mount_of(path, table)
    if mount.kind != b"btrfs":
        raise Refused("unsupported")
    if not os.path.exists("/usr/bin/btrfs"):
        raise Refused("missing", "btrfs-progs")
    # What contains it may be waiting for a restart: this one would be changed in the wrong place
    above = path
    while above != b"/":
        above = os.path.dirname(above)
        outer = mount_of(above, table)
        if outer.device == mount.device:
            try:
                starts_from_default(outer.target, outer, outer.root)
            except Refused as reason:
                if reason.args == ("pending",):
                    raise
    if starts_from_default(path, mount, inside(path, mount)):
        yield None, prepare_native(number, path, mount, table)
        return
    if not inside(path, mount):
        raise Refused("fixed")
    with whole(mount) as top:
        yield top, prepare(name, number, top, path, table)


def plan(name, number):
    """`snapper` or `swap`, and what to warn of; or why it is not possible."""
    try:
        with rollback_plan(name, number) as (top, found):
            yield b"\0".join((b"swap" if top else b"snapper", found.path, found.token))
            for note in found.notes:
                yield b"\0".join(note)
    except Refused as reason:
        yield bytes(reason)


def call(name, *args):
    if getattr(ctypes.CDLL(None, use_errno=True), name)(*args):
        code = ctypes.get_errno()
        raise OSError(code, os.strerror(code), name)


def exchange(a, b):
    """Each one takes the name of the other, at once."""
    call("renameat2", -100, a, -100, b, 2)  # AT_FDCWD, RENAME_EXCHANGE


class Apart:
    """`with` it, this process sees nothing mounted on `targets`. The rest of the system does.

    A folder with something mounted on it can only be renamed from where it is not mounted. It is
    made once, before any of them is renamed: afterwards those mounts have no path.
    """

    def __init__(self, targets):
        self.spaces = [] if not targets else [os.open("/proc/self/ns/mnt", os.O_RDONLY)]
        if targets:
            call("unshare", 0x20000)  # CLONE_NEWNS
            try:
                command(b"/usr/bin/mount", b"--make-rprivate", b"/")
                for target in targets:
                    command(b"/usr/bin/umount", b"-l", target)
                self.spaces.append(os.open("/proc/self/ns/mnt", os.O_RDONLY))
            finally:
                self.__exit__()

    def __enter__(self):
        if self.spaces:
            call("setns", self.spaces[1], 0x20000)

    def __exit__(self, *_):
        if self.spaces:
            call("setns", self.spaces[0], 0x20000)

    def __del__(self):
        for space in self.spaces:
            os.close(space)


def move(old, new, path):
    """Takes the subvolume `path` from one to the other, where at most an empty folder is in its place."""
    with parent(old, path) as (a, name), parent(new, path) as (b, _):
        with contextlib.suppress(FileNotFoundError):
            os.rmdir(name, dir_fd=b)
        os.rename(name, name, src_dir_fd=a, dst_dir_fd=b)


def show(base, path, source, where, create=True):
    """Until the restart, what has moved stays reachable from the version still in use."""
    with parent(base, path) as (fd, name):
        if create:
            os.mkdir(name, 0o700, dir_fd=fd)
        folder = os.open(name, flags, dir_fd=fd)
        try:
            # From the folder itself: nobody can put something else in its path
            command(b"/usr/bin/mount", b"-c", b"-t", b"btrfs", b"-o", b"subvol=/" + where, source, b".",
                    cwd=f"/proc/self/fd/{folder}")
        except OSError:
            if create:
                os.rmdir(name, dir_fd=fd)
            raise
        finally:
            os.close(folder)


def hide(target, create=True):
    command(b"/usr/bin/umount", b"-l", target)
    if create:
        os.rmdir(target)


def given_options(given):
    if options(list(given), {b"--description": text, b"--userdata": text,
                             b"--cleanup-algorithm": lambda v: v == b"" or v in CLEANUPS}) != []:
        raise ValueError("Invalid request")
    return given


@contextlib.contextmanager
def agreed(name, number, token, native):
    """The plan again, only if it is still the one the user agreed to."""
    with rollback_plan(name, number) as (top, found):
        if (top is None) != native or found.token != token:
            raise Refused("changed")
        yield top, found


def rollback(name, number, token, *given):
    given = given_options(given)
    with locked(name), agreed(name, number, token, True):
        return stream([b"snapper", b"-c", name, b"--ambit", b"classic", b"rollback", *given, number])


def swap(name, number, token, *given):
    """Puts a writable copy of a snapshot in the place of the subvolume.

    What was there becomes the contents of a new snapshot of snapper, so nothing is left outside its
    lists. Subvolumes inside it go along to the copy. Any failure undoes the previous steps. If one
    of them cannot be undone it stops there, and nothing is deleted: names may not be what they were.
    It also stops there once the copy can be seen in its place, as others may have written to it.
    """
    given = given_options(given)
    btrfs, snapper = b"/usr/bin/btrfs", (b"/usr/bin/snapper", b"-c", name)
    with locked(name) as call_snapperd, agreed(name, number, token, False) as (top, found):
        path, current = found.path, top + b"/" + found.inside
        done = []  # how to undo each step
        kept = new = b""
        exposed = placed = False
        source = top + b"/" + found.snapshots + b"/" + number + b"/snapshot"

        def subvolume_delete(what):
            command(btrfs, b"subvolume", b"delete", what)

        def delete(what, was, how):
            """Only what this created, whatever its name is now."""
            if identity(what) != was:
                raise OSError(os.fsdecode(what) + " is not what it was")
            how(what)

        def created(what, how):
            done.append(lambda: how(what))  # nothing has changed its name yet
            try:
                was = identity(what)
                if what != new:  # the lock has lasted until here, so it still is the one that was created
                    call_snapperd("ListConfigs")
            except OSError as exc:
                if what != new:  # its number may be of another by now
                    done.pop()
                    raise OSError(f"{exc}\n{os.fsdecode(what[len(top) + 1:])} was created and not deleted") from exc
                raise
            done[-1] = lambda: delete(what, was, how)
            return was

        try:
            kept = command(*snapper, b"create", b"--print-number", *given, output=subprocess.PIPE).strip()
            if not re.fullmatch(rb"[1-9][0-9]*", kept):
                raise OSError("Snapper did not give the number of the new snapshot")
            snapshots = top + b"/" + found.snapshots + b"/"
            kept_name = found.snapshots + b"/" + kept + b"/snapshot"
            kept_path = top + b"/" + kept_name
            # Only this client can: the others are locked out
            saved = created(kept_path, lambda _: call_snapperd("DeleteSnapshots", name, [int(kept)]))
            new = current + b".checkpoints-" + secrets.token_hex(4).encode()
            command(btrfs, b"subvolume", b"snapshot", source, new)
            created(new, subvolume_delete)
            if identity(source) != found.chosen:  # deleted, and its number given to another
                raise Refused("changed")
            unmounted, live = False, path != found.mount.target
            base = path.rstrip(b"/") + b"/"
            if not live and not found.restart:
                # If something is using it, the change waits for the restart
                with contextlib.suppress(OSError):
                    command(b"/usr/bin/umount", path)
                    unmounted = live = True
                    done.append(lambda: command(b"/usr/bin/mount", path))
            over = [] if live else [path] * found.own + [base + n for n in found.held]

            space = Apart(over)

            def rename(change, *args):
                with space:
                    change(*args)

            # It will be the previous one, which is not read-only
            command(btrfs, b"property", b"set", b"-ts", kept_path, b"ro", b"false")
            for each in found.nested:
                rename(move, current, new, each)
                done.append(lambda each=each: rename(move, new, current, each))
            # Through what is mounted above it, or another mount of the same filesystem
            def visible():
                return any(m.device == found.mount.device and m.target not in (path, top)
                           and m.root != found.inside and below(found.inside, m.root)
                           # Unless its own mount hides it there
                           and (live or m.target.rstrip(b"/") + b"/" + found.inside[len(m.root):].strip(b"/") != path)
                           for m in mounts())
            seen, before = visible(), {m.id for m in mounts()}
            rename(exchange, current, new)
            placed = True
            done.append(lambda: rename(exchange, current, new))
            exposed = seen or live and not unmounted  # or as a folder of what is mounted
            # The previous one, now under the provisional name, takes the place of its own snapshot
            rename(exchange, new, kept_path)
            done.append(lambda: rename(exchange, new, kept_path))
            command(btrfs, b"filesystem", b"sync", top)
            if unmounted:
                seen, exposed = exposed, True
                try:
                    command(b"/usr/bin/mount", path)
                except OSError:  # it may fail after mounting it
                    exposed = seen or any(m.target == path for m in mounts())
                    raise
                back = mount_of(path, list(mounts()))
                if (back.device, back.root) != (found.mount.device, found.inside):
                    raise OSError(os.fsdecode(path) + ": another subvolume was mounted")
                command(btrfs, b"property", b"set", b"-ts", kept_path, b"ro", b"true")
            elif not live:
                if found.own:
                    show(b"/", path.strip(b"/"), found.mount.source, kept_name, create=False)
                    done.append(lambda: hide(path, create=False))
                for each in found.nested:
                    show(path, each, found.mount.source, found.inside + b"/" + each)
                    done.append(lambda each=each: hide(base + each))
        except BaseException as exc:
            if placed and not exposed:
                try:
                    # Mounted meanwhile, whoever did it: any part of the filesystem, except the only ones that
                    # this mounts, as undoing it keeps them: the previous version and what was nested in it
                    ours = {kept_name, *(found.inside + b"/" + n for n in found.nested)}
                    # What was mounted keeps its number, but not its path: it follows the names
                    exposed = visible() or any(m.device == found.mount.device and m.id not in before and m.root not in ours
                                               for m in mounts())
                except OSError:
                    exposed = True
            if exposed:
                with contextlib.suppress(OSError):  # not left without it
                    if unmounted and not any(m.target == path for m in mounts()):
                        command(b"/usr/bin/mount", path)
                raise Refused("halfway", kept, new[len(top) + 1:], exc) from exc
            for undo in reversed(done):
                try:
                    undo()
                except OSError as other:
                    raise Refused("halfway", kept, new[len(top) + 1:], f"{exc}\n{other}") from exc
            if isinstance(exc, Refused):
                raise
            raise OSError(str(exc)) from exc
        left = b""
        try:
            delete(new, saved, subvolume_delete)
        except OSError as exc:
            left = new[len(top) + 1:] + b": " + str(exc).encode(errors="replace")
    yield b"\0".join((kept, b"now" if live else b"restart", left))


# ── The session ──

IDLE = 300  # seconds without a request after which the authorization ends
# They may be read again without the user doing anything: they do not keep the session open
PASSIVE = (b"settings", b"roots")


def private():
    """Whether both ends are sockets. Any process of the user could open a pipe again through
    /proc/PID/fd of the application, and write requests in it."""
    return all(stat.S_ISSOCK(os.fstat(fd).st_mode) for fd in (0, 1))


def requests(idle):
    """Each request, until the application closes or nothing is asked for in `idle` seconds. What a
    request takes does not count: the next one is not waited for until it ends."""
    def now():  # also counts while the computer is suspended
        return time.clock_gettime(time.CLOCK_BOOTTIME)
    pending, end = bytearray(), now() + idle
    while (left := end - now()) > 0:
        # Not all at once, as this wait does not count the time suspended
        if not select.select([0], [], [], min(left, 5))[0]:
            continue
        chunk = os.read(0, 1 << 16)
        if not chunk:
            return
        pending += chunk
        if b"\n" not in chunk:
            continue
        *lines, rest = bytes(pending).split(b"\n")
        pending = bytearray(rest)
        for line in lines:
            yield line
            if line.partition(b":")[0] not in PASSIVE:
                end = now() + idle


CHANGES = (b"rollback", b"swap", b"configure", b"cleanup", b"unconfigure", b"adopt", b"shown", b"run")


def described(op, args):
    """What is recorded of a change: what it does, and the configuration and the snapshot, if any. Only
    known words and checked names: never paths, values nor the command."""
    command = {b"run": args, b"shown": args[3:], b"cleanup": args[1:]}.get(op)
    name = number = None
    action = op
    if command is None:
        name = args[0] if args else None
        number = args[1] if op in (b"rollback", b"swap") and len(args) > 1 else None
    elif allowed(command):
        if command[0] == b"systemctl":
            action, name = command[1] + b" " + command[3], None
        elif command[1] == b"-v":
            action, name, number = command[4], command[3], command[5].split(b"..")[0]
        else:
            action, name = command[3], command[2]
            number = command[5] if action == b"modify" else None
    return (action.decode(), name.decode() if name and re.fullmatch(NAME, name) else None,
            number.decode() if number and re.fullmatch(rb"[0-9]{1,10}", number) else None)


def journal(message, priority=6, **fields):
    """Adds an entry to the system journal. Whatever happens with it, the operation goes on."""
    entry = {"MESSAGE": message, "PRIORITY": priority, "SYSLOG_IDENTIFIER": "checkpoints-admin",
             "CHECKPOINTS_APP_ID": "io.github.jsunyermias.Checkpoints", **fields}
    data = "".join(f"{key}={value}\n" for key, value in entry.items() if value is not None)
    try:
        with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as log:
            log.setblocking(False)
            log.sendto(data.encode(), "/run/systemd/journal/socket")
    except Exception:
        pass


def caller():
    """The user that made the socket, according to the kernel."""
    with socket.socket(fileno=os.dup(0)) as peer:
        return struct.unpack("3i", peer.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))[1]


@contextlib.contextmanager
def recorded(op, args, uid):
    """Records that a change starts and how it ends: the caller says it in the list it is given."""
    if op not in CHANGES:
        yield []
        return
    action, name, number = described(op, args)
    fields = {"CHECKPOINTS_OPERATION_ID": secrets.token_hex(16), "CHECKPOINTS_ACTION": action, "CHECKPOINTS_UID": uid,
              "CHECKPOINTS_CONFIG": name, "CHECKPOINTS_SNAPSHOT": number, "CHECKPOINTS_ORIGIN": "helper"}
    journal(f"{action}: started", CHECKPOINTS_EVENT="start", **fields)
    start, outcome = time.monotonic(), []
    try:
        yield outcome
    finally:
        result = outcome[0] if outcome else "interrupted"
        journal(f"{action}: {result}", 6 if result == "done" else 4, CHECKPOINTS_EVENT="outcome",
                CHECKPOINTS_RESULT=result, CHECKPOINTS_DURATION_MS=int((time.monotonic() - start) * 1000), **fields)


def answer(op, args):
    """Does what is asked, writing its output. Returns 0 if it went well, and the detail."""
    global roots
    if op == b"props" and len(args) == 2:
        for path in args:
            try:
                value = lookup(path)
            except FileNotFoundError:
                value = "MISSING"
            except (ValueError, OSError):
                value = "DENIED"
            print("OUT " + value.encode().hex())
        result, detail = 0, b""
    elif op == b"xattrs" and len(args) == 1:
        for entry in attributes(args[0]):
            print("OUT " + entry.hex())
        result, detail = 0, b""
    elif op == b"blocks" and len(args) == 3:
        print("OUT " + changed_blocks(args[0], args[1], int(args[2])).hex())
        result, detail = 0, b""
    elif op == b"fetch" and len(args) == 1:
        for entry in fetch(args[0]):
            print("OUT " + entry.hex())
        result, detail = 0, b""
    elif op == b"directory" and len(args) == 1:
        for entry in directory(args[0]):
            print("OUT " + entry.hex())
        result, detail = 0, b""
    elif op == b"settings" and len(args) == 1:
        for entry in settings(args[0]):
            print("OUT " + entry.hex())
        result, detail = 0, b""
    elif op == b"roots" and not args:
        roots = configured()
        result, detail = 0, b""
    elif op == b"rollback" and len(args) >= 3:
        result, detail = rollback(*args)
    elif op == b"plan" and len(args) == 2 or op == b"swap" and len(args) >= 3:
        for entry in (plan if op == b"plan" else swap)(*args):
            print("OUT " + entry.hex())
        result, detail = 0, b""
    elif op == b"configure" and len(args) >= 3:
        result, detail = configure(*args)
    elif op == b"cleanup" and len(args) > 4:
        result, detail = cleanup(args[0], *args[1:])
    elif op == b"unconfigure" and len(args) == 2:
        result, detail = unconfigure(*args)
    elif op == b"adopt" and len(args) == 3:
        result, detail = adopt(*args)
        if result == 0:
            roots += (args[-1].rstrip(b"/") + b"/",)
    elif op == b"shown" and len(args) > 5:
        result, detail = shown(*args)
    elif op == b"run" and args[3:4] != [b"cleanup"] and not checked(args):
        result, detail = execute(args, False)
        if result == 0 and args[3:4] == [b"create-config"]:
            roots += (args[-1].rstrip(b"/") + b"/",)
    else:
        raise ValueError("Invalid operation")
    return result, detail


def serve(idle=IDLE):
    if not private():
        sys.exit("The administrator session needs a private socket")
    uid = caller()
    print("READY", flush=True)
    for request in requests(idle):
        try:
            op, *fields = request.split(b":")
            args = [bytes.fromhex(f.decode("ascii")) for f in fields]
            with recorded(op, args, uid) as outcome:
                try:
                    result, detail = answer(op, args)
                    outcome.append("failed" if result else "done")
                except Refused as reason:
                    outcome.append("halfway" if reason.args[0] == "halfway" else "refused")
                    raise
                except ValueError:
                    outcome.append("refused")
                    raise
                except Exception:
                    outcome.append("failed")
                    raise
        except Refused as reason:
            result, detail = 1, bytes(reason)
        except (ValueError, OSError) as exc:
            result, detail = 1, str(exc).encode(errors="replace")
        except Exception as exc:  # a mistake here: the session goes on, and the user knows
            result, detail = 1, f"{type(exc).__name__}: {exc}".encode(errors="replace")
        print(("ERR " if result else "OK ") + detail.hex(), flush=True)


if __name__ == "__main__":
    serve()
