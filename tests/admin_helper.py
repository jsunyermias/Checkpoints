"""Exercise the private protocol without invoking Polkit, Snapper or systemd."""
import contextlib
import io
import json
import os
from pathlib import Path
import runpy
import socket
import subprocess
import sys
import tempfile
import time
import types
import unittest
from unittest.mock import patch

helper = runpy.run_path(str(Path(__file__).resolve().parents[1] / "core/src/admin_helper.py"))
# No test may reach the snapperd of this computer
helper["swap"].__globals__["socket"] = None


class Operations(unittest.TestCase):
    def test_directory(self):
        with tempfile.TemporaryDirectory() as root:
            directory = helper["directory"]
            with patch.dict(directory.__globals__, roots=(os.fsencode(root) + b"/",)):
                Path(root, "sub").mkdir()
                Path(root, "link").symlink_to("/")
                Path(root, "file").touch()
                os.mkfifo(Path(root, "pipe"))
                self.assertEqual(set(directory(os.fsencode(root))), {b"dsub", b"olink", b"ffile", b"opipe"})
                for path in ("/", root + "/..", root + "/link", root + "/file"):
                    with self.assertRaises((ValueError, OSError)):
                        list(directory(os.fsencode(path)))

    def test_fetch_only_reads_snapshots(self):
        with tempfile.TemporaryDirectory() as root:
            fetch = helper["fetch"]
            snapshot = Path(root, ".snapshots/3/snapshot")
            (snapshot / "dir").mkdir(parents=True)
            (snapshot / "file").write_bytes(b"x" * 70000)
            os.chmod(snapshot / "file", 0o640)
            os.utime(snapshot / "file", (1000, 1000))
            (snapshot / "link").symlink_to("/etc/shadow")
            os.mkfifo(snapshot / "pipe")
            Path(root, "current").write_bytes(b"x")
            get = lambda path: list(fetch(os.fsencode(path)))
            with patch.dict(fetch.__globals__, roots=(os.fsencode(root) + b"/",)):
                header, *data = get(snapshot / "file")
                self.assertEqual((header, b"".join(data)), (b"f 640 1000", b"x" * 70000))
                self.assertEqual(get(snapshot / "link")[1:], [b"/etc/shadow"])
                self.assertEqual(len(get(snapshot / "dir")), 1)
                for path in (f"{root}/current", f"{root}/.snapshots/3/info.xml", f"{snapshot}/link/x", f"{snapshot}/pipe",
                             f"{snapshot}/../../../current", "/etc/shadow", f"/other{snapshot}/file", f"{snapshot}/none"):
                    with self.assertRaises((ValueError, OSError)):
                        get(path)

    def test_changed_blocks(self):
        import struct
        with tempfile.TemporaryDirectory() as root:
            compare = helper["changed_blocks"]
            old, new = Path(root, "old"), Path(root, "new")

            def run(a, b, first=0):
                old.write_bytes(a)
                new.write_bytes(b)
                out = compare(os.fsencode(old), os.fsencode(new), first)
                bits = "".join(f"{byte:08b}"[::-1] for byte in out[96:])
                size, unit = struct.unpack("<QQ", out[:16])
                return size, unit, [i for i, bit in enumerate(bits) if bit == "1"]

            with patch.dict(compare.__globals__, roots=(os.fsencode(root) + b"/",)):
                data = os.urandom(4096 * 600)
                self.assertEqual(run(data, data), (len(data), 256, []))
                self.assertEqual(run(b"", b""), (0, 1, []))
                other = bytearray(data)
                other[0] ^= 1
                other[4096 * 300 + 4095] ^= 1
                self.assertEqual(run(data, bytes(other)), (len(data), 256, [0, 300 * 16 + 15]))
                self.assertEqual(run(data, bytes(other), 300 * 16 + 8), (len(data), 256, [7]))
                # One is longer: what it adds has changed, also within a block
                self.assertEqual(run(data, data + b"x", 9592), (len(data) + 1, 256, [8]))
                self.assertEqual(run(data[:5000], data[:6000]), (6000, 1, list(range(5000, 6000))))
                self.assertEqual(run(data, data, 50000), (len(data), 256, []))
                # Small ones, byte by byte; from 32 MiB on, by blocks
                self.assertEqual(run(b"one two", b"one Two!"), (8, 1, [4, 7]))
                sizes = {0: 1, 16384: 1, 16385: 2, 1 << 20: 64, 32 << 20: 2048, (32 << 20) + 1: 4096, 1 << 40: 4096}
                self.assertEqual({size: helper["piece"](size) for size in sizes}, sizes)
                # A copy that shares its blocks (where the filesystem can) and one change in it
                import subprocess
                old.write_bytes(data)
                subprocess.run(["cp", "--reflink=auto", old, new], check=True)
                with open(new, "r+b") as f:
                    f.seek(4096 * 40)
                    f.write(b"changed")
                out = compare(os.fsencode(old), os.fsencode(new), 0)
                self.assertEqual([i for i in range(8192) if out[96 + i // 8] >> i % 8 & 1], [40 * 16])
                # Each response says which files they were, and none is given if one is replaced meanwhile
                self.assertEqual(out[16:96], compare(os.fsencode(old), os.fsencode(new), 300)[16:96])
                read = compare.__globals__["read"]
                another = Path(root, "another")

                def replaced(*args):
                    another.write_bytes(data)
                    os.replace(another, new)
                    return read(*args)
                with patch.dict(compare.__globals__, read=replaced), self.assertRaises(helper["Refused"]) as refused:
                    compare(os.fsencode(old), os.fsencode(new), 0)
                self.assertEqual(refused.exception.args, ("changed",))
                self.assertNotEqual(out[16:96], compare(os.fsencode(old), os.fsencode(new), 0)[16:96])
                new.unlink()
                new.symlink_to(old)
                for bad in (new, Path(root), Path("/etc/passwd")):
                    with self.assertRaises((ValueError, OSError)):
                        compare(os.fsencode(old), os.fsencode(bad), 0)

    def test_attributes(self):
        with tempfile.TemporaryDirectory(dir=Path(__file__).resolve().parent) as root:
            attributes = helper["attributes"]
            item = Path(root, "file")
            item.touch()
            try:
                os.setxattr(item, "user.note", b"a\0b")
            except OSError:
                self.skipTest("no extended attributes here")
            with patch.dict(attributes.__globals__, roots=(os.fsencode(root) + b"/",)):
                self.assertIn(b"user.note\0a\0b", list(attributes(os.fsencode(item))))
                Path(root, "link").symlink_to(item)
                self.assertNotIn(b"user.note\0a\0b", list(attributes(os.fsencode(root) + b"/link")))
                with self.assertRaises(ValueError):
                    list(attributes(b"/etc/passwd"))

    def test_allowed(self):
        for command in [
            "snapper -c home cleanup timeline",
            "snapper -c home create-config -t default /home",
            "snapper -c data create-config -t default --fstype lvm(xfs) /srv/data",
            "snapper -c data create-config -t server /srv/data",
            "snapper -c root modify --default 7",
            "snapper -c home cleanup --free-space 20GiB all",
            "snapper -c home cleanup --path /home --free-space 20GiB number",
            "snapper -v -c home undochange 4..0 /home/a",
            "systemctl disable --now snapper-boot.timer",
            "systemctl start --no-block snapper-timeline.service",
        ]:
            self.assertTrue(helper["allowed"](command.encode().split()), command)

    def test_rejects_unexpected_operations(self):
        for command in [
            "snapper -c home delete-config", "snapper -c home cleanup --help",
            "snapper -c data create-config -t default --fstype btrfs /srv/data",
            "snapper -c data create-config -t default --fstype lvm(ext4) relative",
            "snapper -c data create-config -t ../../etc/passwd /srv/data", "snapper -c data create-config /srv/data",
            "snapper -c root modify --default 0", "snapper -c root modify --read-write 7",
            "snapper -c root modify --default --default", "snapper -c root rollback 12", "snapper -v -c root undochange 2..0",
            "snapper -c home cleanup --free-space all", "snapper -c home cleanup --path relative all",
            "snapper -c home create --command reboot",
            "snapper -c home set-config NUMBER_LIMIT=5",  # only with its subvolume: see configure
            "snapper -v -c root undochange 2..0 /../bad",
            "snapper -v -c root undochange -i /tmp/list 2..0",
            "snapper -v -c root undochange --recursive 2..0 /etc",
            "systemctl enable --now other.timer", "systemctl start --no-block snapper-boot.service",
            "bash -c true",
        ]:
            self.assertFalse(helper["allowed"](command.encode().split()), command)

    def test_mounted_from_fstab(self):
        """What is on .snapshots has to be the same after restarting."""
        check, target = helper["mounted_subvolume"], b"/srv/.snapshots"
        for line, expected in (("UUID=1 {} btrfs subvol=@snap 0 0", True), ("UUID=1 {} btrfs subvol=/@snap,noatime 0 0", True),
                               ("UUID=1 {} btrfs subvolid=300 0 0", True), ("UUID=1 {} btrfs subvolid=301 0 0", False),
                               ("UUID=1 {} btrfs subvol=other 0 0", False), ("UUID=1 {} btrfs defaults 0 0", False),
                               ("UUID=2 {} btrfs subvol=@snap 0 0", False), ("UUID=1 {} ext4 subvol=@snap 0 0", False),
                               ("UUID=1 {} btrfs subvol=other,subvolid=300 0 0", False), ("UUID=1 {} btrfs ro,subvol=@snap 0 0", False),
                               ("UUID=1 {} btrfs noauto,subvol=@snap 0 0", False), ("#UUID=1 {} btrfs subvol=@snap 0 0", False),
                               ("UUID=1 {0} btrfs subvol=@snap 0 0\nUUID=2 {0} btrfs subvol=@snap 0 0", False)):
            files = {"/etc/fstab": line.format(target.decode()).encode(),
                     "/proc/self/mountinfo": b"30 1 0:42 /@srv /srv rw - btrfs /dev/x rw\n31 1 0:42 /@snap /srv/.snapshots rw - btrfs /dev/x rw\n"}
            fake = types.SimpleNamespace(lstat=lambda p: types.SimpleNamespace(st_ino=256), path=os.path)
            with patch.dict(check.__globals__, open=lambda p, mode: io.BytesIO(files[p]), os=fake, identity=lambda p: b"300",
                            disk_of={b"UUID=1": b"1", b"UUID=2": b"2", b"/dev/x": b"1"}.get):
                self.assertIs(check(target), expected, line)
                files["/proc/self/mountinfo"] = files["/proc/self/mountinfo"].replace(b"30 1 0:42", b"30 1 0:43")
                self.assertIs(check(target), False, "another filesystem")
                files["/proc/self/mountinfo"] = files["/proc/self/mountinfo"].replace(b"0:43", b"0:42").replace(b".snapshots rw", b".snapshots ro,noatime")
                self.assertIs(check(target), False, "read-only now")

    def test_disk_of_a_label(self):
        # As udev names the links: https://github.com/jsunyermias/Checkpoints/issues/6
        disk_of = helper["disk_of"]
        seen = []
        with patch("os.path.exists", side_effect=lambda p: seen.append(p)):
            for source in (b"LABEL=My Disk", b'LABEL="My Disk"', helper["unescape"](b"LABEL=My\\040Disk"),
                           b"PARTLABEL=a/b\\c", "LABEL=año+1".encode(), b"PARTUUID=12-ab"):
                self.assertIsNone(disk_of(source))
        self.assertEqual(seen, [rb"/dev/disk/by-label/My\x20Disk"] * 3 + [
            rb"/dev/disk/by-partlabel/a\x2fb\x5cc", "/dev/disk/by-label/año+1".encode(), b"/dev/disk/by-partuuid/12-ab"])
        with patch("os.path.exists", return_value=True), patch("os.path.realpath", return_value=b"/dev/sdx1"), \
                patch("os.listdir", return_value=[b"ABC-1"]):
            self.assertEqual(disk_of(b"LABEL=My Disk"), b"abc-1")

    def test_change_only_the_configuration_shown(self):
        change, delete, done = helper["configure"], helper["unconfigure"], []

        @contextlib.contextmanager
        def locked(name):
            done.append("lock")
            yield lambda *a: done.append(a)
            done.append("unlock")

        def settings(name):
            self.assertEqual(done[-1], "lock")  # nobody can put another in its place from here on
            return iter([b"SUBVOLUME\0/srv"])

        with patch.dict(change.__globals__, locked=locked, settings=settings):
            for change_it, changes, call in (
                    (delete, (), ("DeleteConfig", b"data")),
                    (change, (b"NUMBER_LIMIT=5", b"ALLOW_USERS=a\\b\xff\xc3\xb1"),
                     ("SetConfig", b"data", {b"NUMBER_LIMIT": b"5", b"ALLOW_USERS": b"a\\\\b\\xff\xc3\xb1"}))):
                done.clear()
                self.assertEqual(change_it(b"data", b"/srv", *changes), (0, b""))
                self.assertEqual(done, ["lock", call, "unlock"])
                done.clear()
                with self.assertRaises(helper["Refused"]):
                    change_it(b"data", b"/other", *changes)
                self.assertEqual(done, ["lock"])
            done.clear()
            for wrong in ([], [b"SUBVOLUME=/"], [b"NUMBER_LIMIT"], [b"NUMBER_LIMIT=1\nSUBVOLUME=/"], [b"--help"]):
                with self.assertRaises(ValueError):
                    change(b"data", b"/srv", *wrong)
            self.assertEqual(done, [])  # saving nothing never deletes
        with self.assertRaises(ValueError):
            delete(b"../x", b"/srv")

    def test_clean_only_the_configuration_shown(self):
        clean, done = helper["cleanup"], []
        args = b"snapper -c data cleanup number".split()
        with patch.dict(clean.__globals__, settings=lambda name: iter([b"SUBVOLUME\0/srv"]), stream=lambda a: done.append(a) or (0, b"")):
            self.assertEqual(clean(b"/srv", *args), (0, b""))
            with self.assertRaises(helper["Refused"]):
                clean(b"/other", *args)
            for wrong in (args[:-1] + [b"--help"], b"snapper -c data modify --default 7".split(), args[:3]):
                with self.assertRaises(ValueError):
                    clean(b"/srv", *wrong)
        self.assertEqual(len(done), 1)

    def test_restore_only_what_was_shown(self):
        shown, done = helper["shown"], []

        @contextlib.contextmanager
        def locked(name):
            done.append("lock")
            yield None
            done.append("unlock")

        with tempfile.TemporaryDirectory() as root:
            for number, date in ((b"6", b"2023-11-14 22:13:20"), (b"7", b"2023-11-14 22:15:00")):
                folder = os.fsencode(root) + b"/.snapshots/" + number
                os.makedirs(folder)
                Path(os.fsdecode(folder), "info.xml").write_bytes(
                    b"<?xml version=\"1.0\"?>\n<snapshot>\n  <type>single</type>\n  <date>" + date + b"</date>\n</snapshot>\n")
            here = os.fsencode(root)
            undo = lambda numbers: [b"snapper", b"-v", b"-c", b"data", b"undochange", numbers, b"/srv/a"]
            default = [b"snapper", b"-c", b"data", b"modify", b"--default", b"7"]
            run = lambda args, listed, config: done.append(listed) or (0, b"")
            with patch.dict(shown.__globals__, locked=locked, execute=run, settings=lambda name: iter([b"SUBVOLUME\0" + here])):
                for kind, dates, args in ((b"list", b"6=1700000000 7=1700000100", undo(b"6..7")), (b"run", b"7=1700000100", undo(b"7..0")),
                                          (b"run", b"7=1700000100", default)):
                    done.clear()
                    self.assertEqual(shown(kind, here, dates, *args), (0, b""))
                    self.assertEqual(done, ["lock", kind == b"list", "unlock"])
                for subvolume, dates, args in ((b"/other", b"7=1700000100", default), (here, b"7=1700000101", default),
                                               (here, b"7=1700000101", undo(b"7..0")), (here, b"8=5", undo(b"8..0"))):
                    done.clear()
                    with self.assertRaises(helper["Refused"]):
                        shown(b"run", subvolume, dates, *args)
                    self.assertEqual(done, ["lock"])
                done.clear()
                for kind, dates, args in ((b"run", b"", default), (b"run", b"6=1700000000", default), (b"run", b"7=1700000100", undo(b"6..7")),
                                          (b"x", b"7=1700000100", default), (b"run", b"7=1700000100", b"snapper -c data cleanup number".split())):
                    with self.assertRaises(ValueError):
                        shown(kind, here, dates, *args)
                self.assertEqual(done, [])

    def test_messages_to_snapperd(self):
        """What is sent and received, with a socket in the place of the bus."""
        import socket, struct, threading
        Error, got = helper["SnapperError"], []

        def reply(kind, fields=b"", body=b""):
            return struct.pack("<4sIII", b"l" + bytes([kind]) + b"\0\1", len(body), 9, len(fields)) + fields + bytes(-len(fields) % 8) + body

        name = b"error.config_locked"
        sender = b"\7\1s\0" + struct.pack("<I", 4) + b":1.5\0"
        answers = [reply(2), reply(4) + reply(2, sender), reply(2),  # a signal before the answer
                   reply(3, b"\5\1u\0\1\0\0\0" + b"\4\1s\0" + struct.pack("<I", len(name)) + name + b"\0", struct.pack("<I", 3) + b"why\0")]

        def bus(server):
            with server, server.makefile("rb") as stream:
                got.append(stream.readline())
                server.sendall(b"OK 1\r\n")
                stream.readline()
                for answer in answers:
                    head = stream.read(16)
                    size, _, fields = struct.unpack("<III", head[4:])
                    got.append((stream.read(fields + -fields % 8), stream.read(size)))
                    server.sendall(answer)

        with tempfile.TemporaryDirectory() as folder, socket.socket(socket.AF_UNIX) as listening:
            listening.bind(folder + "/bus")
            listening.listen()
            thread = threading.Thread(target=lambda: bus(listening.accept()[0]), daemon=True)
            thread.start()
            real = socket.socket

            class Here(real):
                def connect(self, _):
                    super().connect(folder + "/bus")

            fake = types.SimpleNamespace(socket=Here, AF_UNIX=socket.AF_UNIX)
            with patch.dict(helper["swap"].__globals__, socket=fake), helper["snapperd"]() as call:
                call("DeleteSnapshots", b"data", [7, 8])
                call("SetConfig", b"data", {b"A": b"1", b"BC": b""})
                with self.assertRaises(Error) as failed:
                    call("LockConfig", b"data")
            thread.join()
        self.assertEqual(str(failed.exception), "error.config_locked: why")
        self.assertTrue(got[0].startswith(b"\0AUTH EXTERNAL "))
        self.assertIn(b"DeleteSnapshots\0", got[2][0])
        # From the first answer on, only to the process that gave it
        self.assertEqual([b":1.5\0" in fields for fields, _ in got[1:]], [False, False, True, True])
        self.assertIn(b"sau\0", got[2][0])
        self.assertEqual(got[2][1], b"\4\0\0\0data\0\0\0\0" + struct.pack("<3I", 8, 7, 8))
        self.assertIn(b"sa{ss}\0", got[3][0])
        self.assertEqual(got[3][1], b"\4\0\0\0data\0\0\0\0" + struct.pack("<I", 29) + b"\1\0\0\0A\0\0\0\1\0\0\0" + b"1\0\0\0"
                         + b"\2\0\0\0BC\0\0" + b"\0\0\0\0\0")

    def test_adopt(self):
        """The mounted subvolume is always put back, and nothing with contents is removed."""
        for result, mounted, leftover in ((0, True, False), (1, True, False), (0, True, True), (0, False, False)):
            with self.subTest(result=result, mounted=mounted, leftover=leftover), tempfile.TemporaryDirectory() as top:
                path = os.path.realpath(top).encode()
                target = path + b"/.snapshots"
                os.mkdir(target)
                steps = []

                def execute(args, use_list):
                    self.assertEqual(args, [b"snapper", b"-c", b"root", b"create-config", b"-t", b"default", path])
                    self.assertFalse(os.path.exists(target))
                    steps.append("snapper")
                    if not result:
                        os.mkdir(target)
                        if leftover:
                            os.mkdir(target + b"/1")
                    return result, b""

                def command(*args):
                    steps.append(" ".join("T" if a == target else os.fsdecode(a)
                                          for a in args if b"checkpoints-" not in a))

                scope = helper["adopt"].__globals__
                with patch.dict(scope, execute=execute, command=command, mounted_subvolume=lambda t: mounted):
                    if not mounted:
                        with self.assertRaises(ValueError):
                            helper["adopt"](b"root", b"default", path)
                        self.assertEqual(steps, [])
                        continue
                    self.assertEqual(helper["adopt"](b"root", b"default", path)[0], result)
                self.assertEqual(steps, ["/usr/bin/mount --bind T", "/usr/bin/umount T", "snapper",
                                         "/usr/bin/mount --bind T", "/usr/bin/umount"])
                self.assertEqual(os.path.isdir(target + b"/1"), leftover)
        for bad in ((b"root", b"../x", b"/"), (b"a b", b"default", b"/"), (b"root", b"default", b"/../etc")):
            with self.assertRaises(ValueError):
                helper["adopt"](*bad)

    def test_rollback_only_where_it_lasts(self):
        """What is mounted after restarting has to be what takes the name of the subvolume."""
        check, scope = helper["starts_from_default"], helper["starts_from_default"].__globals__
        Mount = helper["Mount"]

        def run(path, name, cmdline="", fstab=""):
            files = {"/proc/cmdline": cmdline.encode(), "/etc/fstab": fstab.encode()}
            disks = {b"UUID=1": b"1", b"UUID=2": b"2", b"/dev/x": b"1"}
            with patch.dict(scope, open=lambda p, mode: io.BytesIO(files[p]), disk_of=disks.get):
                try:
                    return check(path, Mount(b"0:1", name, path, b"btrfs", b"/dev/x"), name)
                except helper["Refused"] as reason:
                    return reason.args[0]
        self.assertIs(run(b"/", b"@", "root=UUID=1 rootflags=subvol=@ quiet"), False)
        self.assertIs(run(b"/", b"@", "rootflags=compress=zstd,subvol=/@"), False)
        self.assertIs(run(b"/", b"x", "root=UUID=1 ro quiet"), True)
        self.assertEqual(run(b"/", b"@", "rootflags=subvolid=256"), "fixed")
        self.assertEqual(run(b"/", b"@.snapshots/2/snapshot", "rootflags=subvol=@"), "pending")
        line = "UUID=1 /srv\\040a btrfs noatime,{} 0 0\n"
        self.assertIs(run(b"/srv a", b"@srv", fstab=line.format("subvol=@srv")), False)
        self.assertEqual(run(b"/srv a", b"@srv", fstab=line.format("subvol=@srv,subvolid=9")), "fixed")
        self.assertEqual(run(b"/srv a", b"@srv", fstab=line.format("compress=zstd")), "fixed")
        self.assertEqual(run(b"/srv a", b"@srv", fstab=line.format("subvol=@srv").replace("=1", "=2", 1)), "fixed")
        self.assertEqual(run(b"/srv a", b"@srv", fstab=line.format("subvol=@srv").replace("btrfs", "ext4")), "fixed")
        self.assertEqual(run(b"/srv a", b"@srv", fstab="#" + line.format("subvol=@srv")), "fixed")

    def test_kernels_of_the_snapshot(self):
        Mount, scope = helper["Mount"], helper["kernels"].__globals__
        root = Mount(b"0:1", b"@", b"/", b"btrfs", b"/dev/x")
        boot = Mount(b"8:2", b"", b"/boot", b"ext4", b"/dev/y")
        import types
        both = ["vmlinuz-6.10", "vmlinuz-6.9", "initrd.img-6.9"]
        for files, present, expected in (
                (both, {"6.9", "6.10"}, [(b"boot",)]), (both, {"6.9"}, [(b"boot",), (b"kernel", b"6.9")]), (both, set(), None),
                # Named after its package, as in Arch
                (["vmlinuz-linux"], {"6.10"}, [(b"boot",)]), (["vmlinuz-linux"], {"6.9"}, None),
                (["other.efi"], {"6.10"}, [(b"boot",), (b"unknown",)])):
            def isdir(path):
                base, _, version = path.rpartition(b"/")
                return not version or version.decode() in present
            def read(path, mode):
                if path != b"/usr/lib/modules/6.10/pkgbase":
                    raise FileNotFoundError
                return io.BytesIO(b"linux\n")
            fake = types.SimpleNamespace(listdir=lambda p: files if p == "/boot" else ["6.9", "6.10"],
                                         fsencode=os.fsencode, path=types.SimpleNamespace(isdir=isdir))
            with patch.dict(scope, os=fake, open=read):
                self.assertEqual(helper["kernels"](root, [root], b"/s"), [])
                if expected is None:
                    with self.assertRaises(helper["Refused"]):
                        helper["kernels"](root, [root, boot], b"/s")
                else:
                    self.assertEqual(helper["kernels"](root, [root, boot], b"/s"), expected)

    def swapped(self, mode, broken):
        """Swaps names in memory. `broken`: which calls fail. Returns the names, what was deleted and the error.

        What can be seen in the place of the subvolume is written to at once by someone else."""
        busy = mode in ("busy", "later show")
        table = []
        path, current, kept = b"/srv", b"/top/data", b"/top/snaps/9/snapshot"
        target = b"/" if mode == "folder" else path
        plan = helper["Plan"](path, helper["Mount"](b"0:42", b"data", target, b"btrfs", b"/dev/x"), b"data", [b"a", b"b"],
                              False, [], b"snaps", busy, [], b"token", b"chosen")
        names, deleted, calls = {current: "original", b"/top/snaps/4/snapshot": "another" if mode == "replaced before" else "chosen"}, [], []

        def written():
            if names[current] == "copy":
                names[current] = "copy+written"

        def step(what):
            calls.append(what)
            if mode.startswith("later") and b"sync" in what:
                table.append(helper["Mount"](b"0:42", {"later alias": b"", "later there": b"data"}.get(mode, b"data/x"),
                                             path if mode == "later there" else b"/mnt", b"btrfs", b"/dev/x", b"99"))
                written()
            if mode == "later show" and what == b"show" and len(table) == 1:
                table.append(helper["Mount"](b"0:42", b"data", b"/srv/a", b"btrfs", b"/dev/x", b"98"))
                written()
            if len(calls) in broken:
                if mode == "late" and what.startswith(b"/usr/bin/mount"):  # it did it all the same
                    table.append(plan.mount)
                    written()
                raise OSError("broken")

        def command(*args, **_):
            step(b" ".join(args))
            if b"create" in args:
                names[kept] = "saved"
                if mode == "replaced":
                    names[b"/top/snaps/4/snapshot"] = "another"
                return b"9"
            if b"rootid" in args:
                return names[args[-1]].split("+")[0].encode()
            if b"snapshot" in args:
                names[args[-1]] = "copy"
            if b"delete" in args:
                deleted.append(names.pop(args[-1]))
            if args[0] == b"/usr/bin/umount":
                table.remove(plan.mount)
            if args[0] == b"/usr/bin/mount":
                table.append(plan.mount)
                written()

        def call(method, *args):
            step(method.encode())
            if method == "ListConfigs":
                return
            self.assertEqual((method, args), ("DeleteSnapshots", (b"data", [9])))
            deleted.append(names.pop(kept))

        def exchange(a, b):
            step(b"exchange")
            names[a], names[b] = names[b], names[a]
            if mode in ("folder", "alias"):
                written()

        table.append(plan.mount)
        if mode == "alias":
            table.append(helper["Mount"](b"0:42", b"", b"/mnt", b"btrfs", b"/dev/x"))
        scope, error = helper["swap"].__globals__, None
        with patch.dict(scope, rollback_plan=lambda *a: contextlib.nullcontext((b"/top", plan)), command=command,
                        locked=lambda name: contextlib.nullcontext(call),
                        exchange=exchange, move=lambda *a: step(b"move"), show=lambda *a, **k: step(b"show"),
                        hide=lambda *a, **k: step(b"hide"), Apart=lambda *a: contextlib.nullcontext(),
                        mounts=lambda: list(table)):
            try:
                list(helper["swap"](b"data", b"4", b"token"))
            except (OSError, ValueError) as exc:
                error = exc
        chosen = names.pop(b"/top/snaps/4/snapshot")
        self.assertIn(chosen, ("chosen", "another"))
        return names, deleted, error, len(calls)

    def test_a_failed_swap_never_deletes_the_original(self):
        """Whatever fails, also when undoing: the previous contents stay, and where the user is told."""
        for mode in ("busy", "unmounted", "folder", "late", "alias", "later alias", "later bind", "later there", "later show"):
            names, deleted, error, steps = self.swapped(mode, ())
            self.assertIsNone(error)
            there = "copy" if mode == "busy" else "copy+written"
            self.assertEqual((names, deleted), ({b"/top/data": there, b"/top/snaps/9/snapshot": "original"}, ["saved"]))
            for first in range(1, steps + 1):
                once, deleted, error, longest = self.swapped(mode, (first,))
                if error is None:  # in use, or only what was left over is still there
                    self.assertEqual(once[b"/top/snaps/9/snapshot"], "original", first)
                elif isinstance(error, helper["Refused"]):  # already in use: everything stays
                    self.assertEqual((error.args[0], once[b"/top/data"], deleted), ("halfway", "copy+written", []), first)
                    self.assertIn("original", once.values())
                else:  # as it was, with nothing left over
                    self.assertNotIsInstance(error, helper["Refused"])
                    left = {b"/top/snaps/9/snapshot": "saved"} if "not deleted" in str(error) else {}
                    self.assertEqual(once, {b"/top/data": "original", **left}, first)
                for second in range(first + 1, longest + 1):
                    names, deleted, error, _ = self.swapped(mode, (first, second))
                    self.assertNotIn("original", deleted, (first, second))
                    self.assertNotIn("copy+written", deleted, (first, second))
                    self.assertIn("original", names.values(), (first, second))
                    if names[b"/top/data"] != "original" and error is not None:
                        self.assertEqual(error.args[0], "halfway", (first, second))

    def test_the_snapshot_is_replaced_meanwhile(self):
        for mode in ("replaced", "replaced before"):
            names, deleted, error, _ = self.swapped(mode, ())
            self.assertEqual((names, deleted, error.args), ({b"/top/data": "original"}, ["copy", "saved"], ("changed",)), mode)

    def test_only_the_agreed_rollback(self):
        for native, op in ((True, "rollback"), (False, "swap")):
            for top, token in ((None if native else b"/top", b"other"), (b"/top" if native else None, b"token")):
                plan = helper["Plan"](*[None] * 9, b"token", None)
                with patch.dict(helper[op].__globals__, rollback_plan=lambda *a: contextlib.nullcontext((top, plan)),
                                command=None, stream=None,
                                locked=lambda name: contextlib.nullcontext()), self.assertRaises(helper["Refused"]) as refused:
                    list(helper[op](b"root", b"1", token))
                self.assertEqual(bytes(refused.exception), b"refused\0changed")

    def test_lvm_snapshots_have_to_be_the_right_ones(self):
        Mount, readable = helper["Mount"], helper["readable"]
        names = {b"253:4": b"vg-lv", b"253:5": b"vg-lv--snapshot1", b"253:6": b"vg-lv--snapshot12"}
        here = Mount(b"253:4", b"", b"/srv", b"ext4", b"/dev/mapper/vg-lv")

        def volume(device):
            if device not in names:
                raise FileNotFoundError
            return names[device]

        def run(*mounted, kind=b"lvm(ext4)", root=b""):
            table = [here] + [Mount(d, root, b"/srv/.snapshots/1/snapshot", b"ext4", b"x") for d in mounted]
            with patch.dict(readable.__globals__, volume=volume, mounts=lambda: table):
                try:
                    return readable({b"FSTYPE": kind, b"SUBVOLUME": b"/srv"}, b"1", b"0")
                except helper["Refused"] as reason:
                    return reason.args
        self.assertIsNone(run(b"253:5"))
        self.assertIsNone(run(kind=b"btrfs"))
        self.assertEqual(run(b"253:5", root=b"docs"), ("unmounted", b"1"))
        self.assertEqual(run(), ("unseen",))
        for wrong in (b"253:6", b"253:4", b"0:30"):
            self.assertEqual(run(wrong), ("unmounted", b"1"))

    def test_no_second_rollback_before_restarting(self):
        Mount, prepare = helper["Mount"], helper["prepare_native"]
        root = Mount(b"0:42", b"@/.snapshots/3/snapshot", b"/", b"btrfs", b"/dev/x")
        import types
        for active, expected in ((b"304", None), (b"303", ("pending",))):
            ids = {b"/": active, b"/.snapshots/4/snapshot": b"304", b"/.snapshots/7/snapshot": b"307"}

            def command(*args, **_):
                return b"ID 304 gen 19 top level 256 path @/.snapshots/4/snapshot" if b"get-default" in args else b"ro=false"
            with patch.dict(prepare.__globals__, command=command, identity=ids.__getitem__, disk_of=lambda s: b"1",
                            kernels=lambda *a: [], os=types.SimpleNamespace(lstat=lambda p: types.SimpleNamespace(st_ino=256))):
                try:
                    prepare(b"7", b"/", root, [root])
                    refused = None
                except helper["Refused"] as reason:
                    refused = reason.args
                self.assertEqual(refused, expected)

    def test_place_for_a_subvolume(self):
        with tempfile.TemporaryDirectory() as top:
            os.makedirs(top + "/empty")
            os.makedirs(top + "/full/x")
            os.symlink("/", top + "/link")
            for path, expected in ((b"empty", True), (b"new", True), (b"empty/new", True), (b"full", False),
                                   (b"missing/new", False), (b"link", False), (b"link/tmp", False)):
                self.assertEqual(helper["has_place"](os.fsencode(top), path), expected, path)

    def test_rollback_rejects_other_requests(self):
        for args in ((b"-x", b"1"), (b"root", b"0"), (b"root", b"1", b"--root", b"/"),
                     (b"root", b"1", b"--description"), (b"root", b"1", b"extra"), (b"root", b"1", b"--cleanup-algorithm", b"all")):
            for op in ("swap", "rollback"):
                with patch.dict(helper[op].__globals__, command=None, locked=contextlib.nullcontext), self.assertRaises(ValueError):
                    list(helper[op](*args[:2], b"token", *args[2:]))

    def test_settings(self):
        import json
        settings = helper["settings"]
        seen = []

        def command(*args, **_):
            seen.append(args)
            return json.dumps({"ALLOW_USERS": "a b", "QGROUP": "", "SUBVOLUME": "/ñ=1"}).encode()
        with patch.dict(settings.__globals__, command=command):
            self.assertEqual(list(settings(b"home")),
                             [b"ALLOW_USERS\0a b", b"QGROUP\0", "SUBVOLUME\0/ñ=1".encode()])
            for name in (b"", b"-h", b"../x", b"a b", b"a\n"):
                with self.assertRaises(ValueError):
                    list(settings(name))
        self.assertEqual(seen, [(b"/usr/bin/snapper", b"--jsonout", b"-c", b"home", b"get-config")])

    @patch("subprocess.Popen")
    def test_stream_and_private_restore_list(self, popen):
        paths = [b"/abc def", b"/opaque-\xff"]
        prefix = b"snapper -v -c home undochange 4..0".split()
        def verify(cmd, **kwargs):
            self.assertEqual(cmd[:6], b"/usr/bin/snapper -v -c home undochange -i".split())
            self.assertEqual(cmd[-1], b"4..0")
            self.assertEqual(Path(os.fsdecode(cmd[6])).read_bytes(), b"\n".join(paths) + b"\n")
            kwargs["stderr"].write(b"warning")
            return popen.return_value
        popen.side_effect = verify
        proc = popen.return_value.__enter__.return_value
        proc.stdout = [b"modify /abc def\n"]
        proc.wait.return_value = 0
        with contextlib.redirect_stdout(io.StringIO()) as out, \
                patch.dict(helper["execute"].__globals__, known=lambda name: name, readable=lambda *a: self.assertEqual(a, (b"home", b"4", b"0"))):
            self.assertEqual(helper["execute"](prefix + paths, True), (0, b"warning"))
        self.assertEqual(out.getvalue(), "OUT " + b"modify /abc def".hex() + "\n")
        self.assertFalse(os.path.exists(popen.call_args.args[0][6]))

    @patch("subprocess.Popen")
    def test_timer_and_error(self, popen):
        proc = popen.return_value.__enter__.return_value
        proc.stdout = []
        proc.wait.return_value = 1
        args = b"systemctl enable --now snapper-cleanup.timer".split()
        self.assertEqual(helper["execute"](args, False)[0], 1)
        self.assertEqual(popen.call_args.args[0], [b"/usr/bin/systemctl", *args[1:]])



class Session(unittest.TestCase):
    """The loop that reads the requests, in another process with a socket as the application does."""

    def start(self, changes=""):
        ours, theirs = socket.socketpair()
        ours.settimeout(20)
        source = Path(__file__).resolve().parents[1] / "core/src/admin_helper.py"
        # The journal goes to the error output, one entry per line
        code = (f"import json, runpy, sys\nh = runpy.run_path({str(source)!r})\ng = h['serve'].__globals__\n"
                "g['journal'] = lambda m, p=6, **f: print(json.dumps({'MESSAGE': m, **f}), file=sys.stderr, flush=True)\n"
                f"{changes}\nh['serve'](*map(float, sys.argv[1:]))")
        self.errors = tempfile.TemporaryFile()
        self.addCleanup(self.errors.close)
        proc = subprocess.Popen([sys.executable, "-B", "-c", code, "1"], stdin=theirs, stdout=theirs, stderr=self.errors)
        theirs.close()
        self.addCleanup(lambda: (ours.close(), proc.kill(), proc.wait()))
        self.stream = ours.makefile("rb")
        self.addCleanup(self.stream.close)
        self.assertEqual(self.stream.readline(), b"READY\n")
        return ours, proc

    def ask(self, sock, op, *args):
        sock.sendall(b":".join([op, *(a.hex().encode() for a in args)]) + b"\n")
        while (line := self.stream.readline()).startswith(b"OUT "):
            pass
        kind, _, detail = line.rstrip(b"\n").partition(b" ")
        return kind, bytes.fromhex(detail.decode())

    def entries(self):
        self.errors.seek(0)
        return [json.loads(line) for line in self.errors]

    def test_unexpected_errors_do_not_end_it(self):
        sock, _ = self.start("def bad(*a): raise TypeError('oops')\ng['adopt'] = bad")
        self.assertEqual(self.ask(sock, b"adopt", b"home", b"default", b"/secret"), (b"ERR", b"TypeError: oops"))
        self.assertEqual(self.ask(sock, b"nothing")[0], b"ERR")
        sock.sendall(b"run:zz\n")
        self.assertTrue(self.stream.readline().startswith(b"ERR "))
        first, last = self.entries()
        self.assertEqual((last["CHECKPOINTS_RESULT"], last["CHECKPOINTS_CONFIG"], last["CHECKPOINTS_UID"]), ("failed", "home", os.getuid()))
        self.assertEqual(first["CHECKPOINTS_OPERATION_ID"], last["CHECKPOINTS_OPERATION_ID"])
        self.assertNotIn("secret", str((first, last)))
        self.assertNotIn("oops", str((first, last)))

    def test_it_expires_without_use(self):
        slow = "import time\ndef slow(*a): time.sleep(1.5); return 0, b''\ng['configure'] = slow\ng['settings'] = lambda n: ()"
        sock, proc = self.start(slow)
        # It takes longer than that, and the time starts to count afterwards
        self.assertEqual(self.ask(sock, b"configure", b"a", b"/", b"X=1")[0], b"OK")
        start = time.monotonic()
        with self.assertRaises((BrokenPipeError, ConnectionResetError)):
            while time.monotonic() - start < 10:  # what may be read by itself does not extend it
                time.sleep(0.1)
                if self.ask(sock, b"settings", b"a")[0] != b"OK":
                    raise BrokenPipeError
        self.assertLess(time.monotonic() - start, 5)
        self.assertEqual(proc.wait(10), 0)

    def test_it_ends_with_the_application(self):
        sock, proc = self.start()
        sock.shutdown(socket.SHUT_WR)
        self.assertEqual(proc.wait(10), 0)

    def test_what_is_recorded(self):
        described = helper["described"]
        for op, args, expected in [
                ("rollback", "home 12 token", ("rollback", "home", "12")),
                ("configure", "home /home ALLOW_USERS=alice", ("configure", "home", None)),
                ("configure", "../x /home A=1", ("configure", None, None)),
                ("cleanup", "/home snapper -c home cleanup --path /secret number", ("cleanup", "home", None)),
                ("shown", "run /home 3=1 snapper -v -c home undochange 3..0 /home/secret", ("undochange", "home", "3")),
                ("shown", "run /home 3=1 snapper -c home modify --default 3", ("modify", "home", "3")),
                ("run", "systemctl enable --now snapper-boot.timer", ("enable snapper-boot.timer", None, None)),
                ("run", "sh -c secret", ("run", None, None)), ("run", "", ("run", None, None)),
                ("shown", "", ("shown", None, None)), ("swap", "", ("swap", None, None))]:
            self.assertEqual(described(op.encode(), args.encode().split()), expected, (op, args))

    def test_the_journal_never_stops_an_operation(self):
        with patch.dict(helper["journal"].__globals__, socket=None):
            helper["journal"]("x", A="b")
        with tempfile.TemporaryDirectory() as folder, socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as log:
            log.bind(folder + "/log")
            real = socket.socket

            class Redirected(real):
                def sendto(self, data, path):
                    return super().sendto(data, folder + "/log")
            fake = types.SimpleNamespace(socket=Redirected, AF_UNIX=socket.AF_UNIX, SOCK_DGRAM=socket.SOCK_DGRAM)
            with patch.dict(helper["journal"].__globals__, socket=fake):
                helper["journal"]("rollback: done", CHECKPOINTS_CONFIG="home", CHECKPOINTS_SNAPSHOT=None)
            lines = log.recv(4096).decode().splitlines()
        self.assertIn("MESSAGE=rollback: done", lines)
        self.assertIn("CHECKPOINTS_CONFIG=home", lines)
        self.assertFalse(any("SNAPSHOT" in line for line in lines))


if __name__ == "__main__":
    unittest.main()
