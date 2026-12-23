"""Exercise the private protocol without invoking Polkit, Snapper or systemd."""
import contextlib
import io
import os
from pathlib import Path
import runpy
import unittest
from unittest.mock import patch

helper = runpy.run_path(str(Path(__file__).resolve().parents[1] / "src/admin_helper.py"))


class Operations(unittest.TestCase):
    def test_directory(self):
        import tempfile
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

    def test_allowed(self):
        for command in [
            "snapper -c home cleanup timeline", "snapper -c home delete-config",
            "snapper -c home create-config -t default /home", "snapper -c root rollback 12",
            "snapper -c data create-config -t default --fstype lvm(xfs) /srv/data",
            "snapper -c home set-config TIMELINE_CREATE=yes", "snapper -v -c home undochange 4..0",
            "systemctl disable --now snapper-boot.timer",
            "systemctl start --no-block snapper-timeline.service",
        ]:
            self.assertTrue(helper["allowed"](command.encode().split()), command)

    def test_rejects_unexpected_operations(self):
        for command in [
            "snapper -c ../root delete-config", "snapper -c home cleanup --help",
            "snapper -c data create-config -t default --fstype btrfs /srv/data",
            "snapper -c data create-config -t default --fstype lvm(ext4) relative",
            "snapper -c home set-config SUBVOLUME=/", "snapper -c home rollback 0",
            "snapper -v -c root undochange 2..0 /../bad",
            "snapper -v -c root undochange -i /tmp/list 2..0",
            "snapper -v -c root undochange --recursive 2..0 /etc",
            "systemctl enable --now other.timer", "systemctl start --no-block snapper-boot.service",
            "bash -c true",
        ]:
            self.assertFalse(helper["allowed"](command.encode().split()), command)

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
        with contextlib.redirect_stdout(io.StringIO()) as out:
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


if __name__ == "__main__":
    unittest.main()
