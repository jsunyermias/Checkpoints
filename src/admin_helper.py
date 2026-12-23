"""Checkpoints session. Only explicit operations are accepted. Invoked with isolated Python and private pipes."""
import os
import re
import subprocess
import tempfile
import stat
import sys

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


def lookup(path):
    if not path.startswith(b"/") or not (path.rstrip(b"/") + b"/").startswith(roots):
        return "DENIED"
    parts = [p for p in path.split(b"/") if p]
    if b".." in parts or b"." in parts:
        return "DENIED"
    # Pin each parent directory without following links into another tree.
    fd = os.open(b"/", flags)
    try:
        for component in parts[:-1]:
            child = os.open(component, flags, dir_fd=fd)
            os.close(fd)
            fd = child
        name = parts[-1] if parts else b"."
        m = os.stat(name, dir_fd=fd, follow_symlinks=False)
        kind = kinds.get(stat.S_IFMT(m.st_mode), "other")
        link = "LINK\t" + os.readlink(name, dir_fd=fd).hex() if stat.S_ISLNK(m.st_mode) else "NOLINK"
        return (f"{kind}\t{m.st_size}\t{stat.S_IMODE(m.st_mode):o}\t{m.st_uid}\t{m.st_gid}"
                f"\t{m.st_mtime_ns // 1000000000}\n{link}")
    finally:
        os.close(fd)


KEYS = set(b"""
TIMELINE_CREATE TIMELINE_CLEANUP TIMELINE_LIMIT_HOURLY TIMELINE_LIMIT_DAILY
TIMELINE_LIMIT_WEEKLY TIMELINE_LIMIT_MONTHLY TIMELINE_LIMIT_QUARTERLY
TIMELINE_LIMIT_YEARLY TIMELINE_MIN_AGE NUMBER_CLEANUP NUMBER_LIMIT
NUMBER_LIMIT_IMPORTANT NUMBER_MIN_AGE EMPTY_PRE_POST_CLEANUP
EMPTY_PRE_POST_MIN_AGE SPACE_LIMIT FREE_LIMIT ALLOW_USERS ALLOW_GROUPS SYNC_ACL
""".split())


def absolute(path):
    return path.startswith(b"/") and b".." not in path.split(b"/") and b"\0" not in path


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
    if len(rest) < 3 or rest[0] != b"-c" or not re.fullmatch(rb"[A-Za-z0-9_][A-Za-z0-9_.-]*", rest[1]):
        return False
    op, params = rest[2], rest[3:]
    if verbose:
        return (op == b"undochange" and bool(params)
                and bool(re.fullmatch(rb"[1-9][0-9]*\.\.[0-9]+", params[0]))
                and all(absolute(p) for p in params[1:]))
    if op == b"delete-config":
        return not params
    if op == b"create-config":
        if len(params) == 5 and params[2] == b"--fstype" and params[3] in (b"lvm(ext4)", b"lvm(xfs)"):
            params = params[:2] + params[4:]
        return len(params) == 3 and params[:2] == [b"-t", b"default"] and absolute(params[2])
    if op == b"rollback":
        return len(params) == 1 and params[0].isdigit() and int(params[0]) > 0
    if op == b"cleanup":
        return len(params) == 1 and params[0] in (b"number", b"timeline", b"empty-pre-post")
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
            elif op == b"directory" and len(args) == 1:
                for entry in directory(args[0]):
                    print("OUT " + entry.hex())
                result, detail = 0, b""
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
