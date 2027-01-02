// What the GNOME Shell extension does with the answers of snapperd: gjs -m tests/extension.js
import Gio from "gi://Gio";
import GLib from "gi://GLib";
import System from "system";
import {cleanups, denied, entries, escape, hiddenNames, isLvm, isMounted, openPres, parse, parseUserdata, run, Snapper, unescape} from "../extension/snapper.js";

let failures = 0;
function same(name, got, wanted) {
    if (JSON.stringify(got) === JSON.stringify(wanted))
        return;
    failures++;
    printerr(`${name}: ${JSON.stringify(got)} instead of ${JSON.stringify(wanted)}`);
}

same("bytes", unescape("caf\\xc3\\xa9 a\\\\b"), "café a\\b");
let refused = false;
try {
    unescape("/\\xff", true);
} catch {
    refused = true;
}
same("a path that is not UTF-8", refused, true);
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
same("denied", [denied(new Error("GDBus.Error:error.no_permissions: x")), denied(new Error("error.unknown")),
    denied(new Error("GDBus.Error:org.freedesktop.DBus.Error.AccessDenied: x")), denied(new Error("GDBus.Error:error.failed: AccessDenied"))],
[true, false, true, false]);

same("LVM", [{FSTYPE: "lvm(ext4)"}, {FSTYPE: "btrfs"}, {}].map(isLvm), [true, false, false]);
const volumes = {"253:4": "vg-lv", "253:5": "vg-lv--snapshot1", "253:300": "vg-lv--snapshot2", "253:7": "vg-other--snapshot1"};
const place = (n, where = "srv") => `/${where}/.snapshots/${n}/snapshot`;
const mounted = (device, number, root = "/") => isMounted([["253:5", 1], ["253:300", 2], ["253:7", 1]].map(([id, n]) =>
    `31 1 ${id} ${root} /srv/.snapshots/${n}/snapshot ro - ext4 /dev/x ro`).join("\n"), place(number), device, 0xfd04, number, d => volumes[d]);
same("mounted", [mounted(0xfd05, 1), mounted(0x10fd2c, 2), mounted(0xfd05, 2), mounted(0x1e, 1), mounted(0xfd07, 1), mounted(0xfd05, 1, "/docs")],
    [false, true, false, false, false, false]);
// Another mount of the same volume, and a name with a space
const twice = (roots, folder) => isMounted(Object.entries(roots).map(([where, root]) =>
    `31 1 253:5 ${root} /${where}/.snapshots/1/snapshot ro - ext4 /dev/x ro`).join("\n"), folder, 0xfd05, 0xfd04, 1, d => volumes[d]);
same("which mount", [twice({srv: "/docs", other: "/"}, place(1)), twice({other: "/docs", srv: "/"}, place(1)), twice({"a\\040b": "/"}, place(1, "a b"))],
    [false, true, true]);

// Deleting: snapperd as an object, without its bus
async function deletion(change, fails = [], path = "/srv") {
    let rows = [row(7, 1, 0, "one"), row(8, 2, 7, "two")];
    const client = Object.create(Snapper.prototype);
    let asked = 0;
    const locks = [];
    let held = false;
    client._call = async (method, _, args, cancellable, to) => {
        if (method === "GetNameOwner")
            return [":1.0"];
        if (method === "LockConfig")
            held = true;
        same("to the process that has the lock", to, held ? ":1.0" : "org.opensuse.Snapper");
        if (method === "ListSnapshots")
            return [rows];
        if (method === "ListConfigs")
            return [[["x", path, {}]]];
        if (method !== "DeleteSnapshots") {
            locks.push(method);
            return [];
        }
        asked++;
        for (const number of args[1]) {
            if (fails.includes(number))
                throw new Error("in use");
            rows = rows.filter(([n]) => n !== number);
        }
        return [];
    };
    const [shown] = entries(await client.snapshots("x"));
    rows = change(rows);
    const result = await client.delete("x", "/srv", shown.shown).catch(error => error.message);
    same("held", locks, ["LockConfig", "UnlockConfig"]);
    return [asked, result?.left ? [result.left, result.failure?.message ?? null] : result];
}
same("deleted", await deletion(rows => rows), [1, [[], null]]);
same("another with that number", await deletion(([a]) => [a, [8, 2, 7, 999, 0, "two", "", {}]]), [0, null]);
same("the same second", await deletion(([a]) => [a, [8, 2, 7, 80, 0, "two", "number", {important: "yes"}]]), [0, null]);
same("the same ones of another subvolume", await deletion(rows => rows, [], "/other"), [0, null]);
same("only one", await deletion(rows => rows, [8]), [1, [[8], "in use"]]);
same("none", await deletion(rows => rows, [7]), [1, "in use"]);

// Nothing is done with another configuration, nor with another snapshot, than those shown
async function locked(work, {path = "/srv", rows = [row(7, 0, 0, "one")]} = {}) {
    const client = Object.create(Snapper.prototype);
    const calls = [];
    let held = 0;
    client._call = async (method, _, args, cancellable, to) => {
        await null;
        if (method === "GetNameOwner")
            return [":1.0"];
        if (method === "ListConfigs")
            return [[["x", path, {}]]];
        if (method === "ListSnapshots")
            return [rows];
        if (method === "LockConfig" || method === "UnlockConfig") {
            held += method === "LockConfig" ? 1 : -1;
            same("one at a time", held, method === "LockConfig" ? 1 : 0);
            return [];
        }
        same("held", [held, to], [1, ":1.0"]);
        calls.push(method);
        return [9];
    };
    return [await work(client), calls];
}
const [seven] = parse([row(7, 0, 0, "one")]);
const values = {kind: 0, source: 0, readOnly: true, description: "", cleanup: "", userdata: {}};
const make = change => client => client.create("x", "/srv", [seven], {...values, ...change});
same("created", await locked(make({})), [9, ["CreateSingleSnapshot"]]);
same("created in another one", await locked(make({}), {path: "/other"}), [null, []]);
same("copied", await locked(make({source: 7})), [9, ["CreateSingleSnapshotV2"]]);
same("copied from another one", await locked(make({source: 7}), {rows: [row(7, 0, 0, "two")]}), [null, []]);
same("closed", await locked(make({kind: 2, pre: 7})), [9, ["CreatePostSnapshot"]]);
same("closed another one", await locked(make({kind: 2, pre: 7}), {rows: []}), [null, []]);
same("cleaned another one", await locked(client => client.clean("x", "/srv", ["number"]), {path: "/other"}), [null, []]);
same("around in another one", await locked(client => client.createAround("x", "/srv", values), {path: "/other"}), [null, []]);
async function opened(lvm, {path = "/srv", description = "one"} = {}) {
    const client = Object.create(Snapper.prototype);
    const calls = [];
    client._call = async (method, _, args, cancellable, to) => {
        if (method === "GetNameOwner")
            return [":1.0"];
        same("to the process that has the lock", to, ":1.0");
        if (method === "ListConfigs")
            return [[["x", path, {}]]];
        if (method === "ListSnapshots")
            return [[row(7, 0, 0, description)]];
        if (method === "GetConfig")
            return [["x", "/srv", {FSTYPE: lvm ? "lvm(ext4)" : "btrfs"}]];
        calls.push([method, args[2]].filter(x => x !== undefined).join(" "));
        return ["/srv/.snapshots/7/snapshot"];
    };
    const folder = await client.folder("x", "/srv", seven);
    return [folder?.get_path() ?? folder, calls];
}
const held = (...calls) => ["LockConfig", ...calls, "UnlockConfig"];
same("opened", await opened(false), ["/srv/.snapshots/7/snapshot", held("MountSnapshot true")]);
same("opened another one", await opened(false, {description: "two"}), [undefined, held()]);
same("opened in another one", await opened(true, {path: "/other"}), [undefined, held()]);
same("opened, not seen", await opened(true), [null, held("MountSnapshot false", "UmountSnapshot false")]);
same("two at once", await locked(client => Promise.all([make({})(client), make({})(client)])),
    [[9, 9], ["CreateSingleSnapshot", "CreateSingleSnapshot"]]);

same("errors", await run(["sh", "-c", "echo out; echo bad >&2"]), "bad");
same("many errors", (await run(["sh", "-c", "yes | head -c 300000 >&2"], 100)).length, 105);
same("failed", await run(["sh", "-c", "echo bad >&2; exit 3"]).catch(error => error.message), "bad");

// As Checkpoints writes it
const [file, stream] = Gio.File.new_tmp(null);
stream.close(null);
file.replace_contents("[hidden]\n0=home\n1=my data\n\n[sidebar]\nshow-hidden=true\n", null, false, Gio.FileCreateFlags.NONE, null);
same("hidden", hiddenNames(file.get_path()), ["home", "my data"]);
file.delete(null);
same("nothing hidden", hiddenNames(file.get_path()), []);

// What only runs inside GNOME Shell, or in its window of preferences, can at least be read
const extension = Gio.File.new_for_uri(import.meta.url).resolve_relative_path("../../extension");
for (const info of extension.enumerate_children("standard::name", Gio.FileQueryInfoFlags.NONE, null)) {
    const name = info.get_name();
    if (!name.endsWith(".js"))
        continue;
    try {
        Reflect.parse(new TextDecoder().decode(extension.get_child(name).load_contents(null)[1]), {target: "module"});
    } catch (error) {
        same(name, error.message, null);
    }
}

// The compiled preferences are those of the source
function preferences(folder) {
    const {"settings-schema": id} = JSON.parse(new TextDecoder().decode(extension.get_child("metadata.json").load_contents(null)[1]));
    const schema = Gio.SettingsSchemaSource.new_from_directory(folder, null, false).lookup(id, false);
    return schema.list_keys().sort().map(key => [key, schema.get_key(key).get_default_value().print(true), schema.get_key(key).get_range().print(true)]);
}
const schemas = extension.get_child("schemas").get_path();
same("preferences", preferences(schemas).map(([key, value]) => [key, value]), [["appearance", "'default'"], ["location", "'top-bar'"], ["width", "400"]]);
if (GLib.find_program_in_path("glib-compile-schemas")) {
    const compiled = GLib.Dir.make_tmp(null);
    await run(["glib-compile-schemas", "--strict", `--targetdir=${compiled}`, schemas]);
    same("compiled preferences", preferences(schemas), preferences(compiled));
    Gio.File.new_for_path(`${compiled}/gschemas.compiled`).delete(null);
    Gio.File.new_for_path(compiled).delete(null);
}

print(failures ? `extension: ${failures} failed` : "extension: OK");
System.exit(failures ? 1 : 0);
