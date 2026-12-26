"""Checkpoints session. Only explicit operations are accepted. Invoked with isolated Python and private pipes."""
import contextlib
import fcntl
import json
import os
import re
import stat
import struct
import subprocess
import sys
import tempfile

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
SLICE = 8192  # blocks compared per request (32 MiB), so that the application can stop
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


def changed_blocks(old, new, first):
    """Size of the longest file (8 bytes) and a bit per block, from block `first`: whether it differs."""
    with regular(old) as a, regular(new) as b:
        sizes = os.fstat(a).st_size, os.fstat(b).st_size
        count = max(0, min(SLICE, (max(sizes) + BLOCK - 1) // BLOCK - first))
        shared = set()
        try:
            # On Btrfs, the blocks that both versions share on the disk need not be read
            if count and filesystem(a) == filesystem(b):
                x, y = addresses(a, first, count), addresses(b, first, count)
                whole = min(sizes) // BLOCK
                shared = {block for block, where in x.items() if block < whole and y.get(block) == where}
        except OSError:
            pass
        bits = bytearray((count + 7) // 8)
        for start in range(first, first + count, 256):
            blocks = [n for n in range(start, min(start + 256, first + count)) if n not in shared]
            if not blocks:
                continue
            base, length = blocks[0], (blocks[-1] + 1 - blocks[0]) * BLOCK
            x, y = read(a, base * BLOCK, length), read(b, base * BLOCK, length)
            if x == y:
                continue
            for n in blocks:
                at = (n - base) * BLOCK
                if x[at:at + BLOCK] != y[at:at + BLOCK]:
                    bits[(n - first) // 8] |= 1 << (n - first) % 8
        return struct.pack("<Q", max(sizes)) + bits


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
        return (op == b"undochange" and bool(params)
                and bool(re.fullmatch(rb"[1-9][0-9]*\.\.[0-9]+", params[0]))
                and all(absolute(p) for p in params[1:]))
    if op == b"delete-config":
        return not params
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
    if op == b"rollback":
        params = options(params, {
            b"--description": text, b"--userdata": text,
            b"--cleanup-algorithm": lambda v: v == b"" or v in CLEANUPS})
        return params is not None and len(params) == 1 and bool(re.fullmatch(rb"[1-9][0-9]*", params[0]))
    if op == b"cleanup":
        params = options(params, {
            b"--path": absolute, b"--free-space": lambda v: re.fullmatch(rb"[1-9][0-9]*GiB", v)})
        return params is not None and len(params) == 1 and params[0] in CLEANUPS + (b"all",)
    if op == b"set-config":
        return bool(params) and all(
            b"=" in x and x.partition(b"=")[0] in KEYS and not any(c in x for c in (b"\n", b"\r"))
            for x in params)
    return False


def execute(args, use_list):
    if not allowed(args):
        raise ValueError("Invalid request")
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
        detail = errors.read().strip()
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
        listed = any(len(e) > 1 and not e[0].startswith(b"#") and unescape(e[1]) == target
                     for e in map(bytes.split, f))
    return (listed and len(here) == 1 and here[0][here[0].index(b"-") + 1] == b"btrfs"
            and os.lstat(target).st_ino == 256)


def command(*args, output=subprocess.DEVNULL):
    done = subprocess.run(args, stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.PIPE,
                          cwd="/", env={"PATH": "/usr/sbin:/usr/bin", "LC_ALL": "C"})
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


def serve():
    global roots
    print("READY", flush=True)
    for request in sys.stdin.buffer:
        try:
            op, *fields = request.rstrip(b"\n").split(b":")
            args = [bytes.fromhex(f.decode("ascii")) for f in fields]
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
            elif op == b"directory" and len(args) == 1:
                for entry in directory(args[0]):
                    print("OUT " + entry.hex())
                result, detail = 0, b""
            elif op == b"settings" and len(args) == 1:
                for entry in settings(args[0]):
                    print("OUT " + entry.hex())
                result, detail = 0, b""
            elif op == b"adopt" and len(args) == 3:
                result, detail = adopt(*args)
                if result == 0:
                    roots += (args[-1].rstrip(b"/") + b"/",)
            elif op in (b"run", b"list"):
                result, detail = execute(args, op == b"list")
                if result == 0 and args[3:4] == [b"create-config"]:
                    roots += (args[-1].rstrip(b"/") + b"/",)
            else:
                raise ValueError("Invalid operation")
        except (ValueError, OSError) as exc:
            result, detail = 1, str(exc).encode(errors="replace")
        print(("ERR " if result else "OK ") + detail.hex(), flush=True)


if __name__ == "__main__":
    serve()
