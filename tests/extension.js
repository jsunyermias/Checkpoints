// What the GNOME Shell extension does with the answers of snapperd: gjs -m tests/extension.js
import Gio from "gi://Gio";
import System from "system";
import {cleanups, denied, entries, escape, hiddenNames, isLvm, isMounted, openPres, parse, parseUserdata, unescape} from "../extension/snapper.js";

let failures = 0;
function same(name, got, wanted) {
    if (JSON.stringify(got) === JSON.stringify(wanted))
        return;
    failures++;
    printerr(`${name}: ${JSON.stringify(got)} instead of ${JSON.stringify(wanted)}`);
}

same("bytes", unescape("caf\\xc3\\xa9 a\\\\b"), "café a\\b");
same("round trip", unescape(escape("ñ \\x41 \\")), "ñ \\x41 \\");

const row = (number, kind, pre, description) => [number, kind, pre, number * 10, 0, description, "", {}];
const snapshots = parse([row(0, 0, 0, "current"), row(1, 0, 0, "first"), row(2, 1, 0, "before"), row(3, 2, 2, "after"), row(4, 2, 9, "alone"), row(5, 1, 0, "open")]);
const list = entries(snapshots);
same("order and pairs", list.map(e => e.label), ["#5", "#4", "#2 → #3", "#1"]);
const crossed = parse([row(1, 1, 0, ""), row(2, 0, 0, ""), row(3, 2, 1, "")]);
same("order of a pair around another", entries(crossed).map(e => e.label), ["#2", "#1 → #3"]);
same("both are deleted", list[2].numbers, [2, 3]);
same("description of a pair", list[2].description, "before");
same("pairs to close", openPres(snapshots).map(s => s.number), [5]);
same("user data", ["", " a = 1, b=x=y,", "a", "=1"].map(parseUserdata), [{}, {a: "1", b: "x=y"}, null, null]);

same("cleanups", cleanups({NUMBER_CLEANUP: "yes", TIMELINE_CLEANUP: "no", EMPTY_PRE_POST_CLEANUP: "yes"}), ["number", "empty-pre-post"]);
same("denied", [denied(new Error("GDBus.Error:error.no_permissions: x")), denied(new Error("error.unknown"))], [true, false]);

same("LVM", [{FSTYPE: "lvm(ext4)"}, {FSTYPE: "btrfs"}, {}].map(isLvm), [true, false, false]);
const volumes = {"253:4": "vg-lv", "253:5": "vg-lv--snapshot1", "253:300": "vg-lv--snapshot2", "253:7": "vg-other--snapshot1"};
const mounted = (device, number, root = "/") => isMounted([["253:5", 1], ["253:300", 2], ["253:7", 1]].map(([id, n]) =>
    `31 1 ${id} ${root} /srv/.snapshots/${n}/snapshot ro - ext4 /dev/x ro`).join("\n"), device, 0xfd04, number, d => volumes[d]);
same("mounted", [mounted(0xfd05, 1), mounted(0x10fd2c, 2), mounted(0xfd05, 2), mounted(0x1e, 1), mounted(0xfd07, 1), mounted(0xfd05, 1, "/docs")],
    [true, true, false, false, false, false]);

// As Checkpoints writes it
const [file, stream] = Gio.File.new_tmp(null);
stream.close(null);
file.replace_contents("[hidden]\n0=home\n1=my data\n\n[sidebar]\nshow-hidden=true\n", null, false, Gio.FileCreateFlags.NONE, null);
same("hidden", hiddenNames(file.get_path()), ["home", "my data"]);
file.delete(null);
same("nothing hidden", hiddenNames(file.get_path()), []);

print(failures ? `extension: ${failures} failed` : "extension: OK");
System.exit(failures ? 1 : 0);
