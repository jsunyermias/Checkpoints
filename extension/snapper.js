// SPDX-License-Identifier: GPL-3.0-or-later
// What the menu needs of snapperd, and of the choices made in Checkpoints.

import Gio from "gi://Gio";
import GLib from "gi://GLib";

const NAME = "org.opensuse.Snapper";
const PATH = "/org/opensuse/Snapper";
// Deleting can take long
const TIMEOUT = 10 * 60 * 1000;

export const SINGLE = 0;
export const PRE = 1;
export const POST = 2;

const CLEANUPS = [
    ["NUMBER_CLEANUP", "number"],
    ["TIMELINE_CLEANUP", "timeline"],
    ["EMPTY_PRE_POST_CLEANUP", "empty-pre-post"],
];

/** snapperd sends the bytes that are not ASCII as \xNN, and a backslash as two. `exact`: it fails if
 *  they are not UTF-8, instead of being taken for something else. */
export function unescape(text, exact = false) {
    const bytes = [];
    for (const [part] of text.matchAll(/\\x[0-9a-fA-F]{2}|\\\\|[^\\]+|\\/g)) {
        if (part.startsWith("\\x") && part.length === 4)
            bytes.push(parseInt(part.slice(2), 16));
        else
            bytes.push(...new TextEncoder().encode(part === "\\\\" ? "\\" : part));
    }
    return new TextDecoder("utf-8", {fatal: exact}).decode(new Uint8Array(bytes));
}

export function escape(text) {
    return text.replaceAll("\\", "\\\\");
}

/** The answer of ListSnapshots, without the current system. */
export function parse(rows) {
    return rows.filter(([number]) => number !== 0).map(row => [row, ...row]).map(([row, number, kind, pre, date, user, description]) =>
        ({row: JSON.stringify(row, (_, value) => value?.constructor === Object ? Object.entries(value).sort() : value), number, kind, pre, date, user, description: unescape(description).trim()}));
}

/** The pre snapshots that still have no post, the newest first. */
export function openPres(snapshots) {
    const closed = new Set(snapshots.filter(s => s.kind === POST).map(s => s.pre));
    return snapshots.filter(s => s.kind === PRE && !closed.has(s.number)).reverse();
}

/** `key=value, key=value`, as snapper reads it. Null if it is not that. */
export function parseUserdata(text) {
    const data = {};
    for (const part of text.split(",").map(p => p.trim()).filter(Boolean)) {
        const at = part.indexOf("=");
        const key = part.slice(0, Math.max(at, 0)).trim();
        if (!key)
            return null;
        data[key] = part.slice(at + 1).trim();
    }
    return data;
}

/** As the list of Checkpoints: the newest first, and a pre and its post together. */
export function entries(snapshots) {
    const numbers = new Set(snapshots.filter(s => s.kind === PRE).map(s => s.number));
    const posts = new Map(snapshots.filter(s => s.kind === POST).map(s => [s.pre, s]));
    return snapshots
        .filter(s => !(s.kind === POST && numbers.has(s.pre)))
        .map(s => {
            const post = s.kind === PRE ? posts.get(s.number) : undefined;
            return {
                number: s.number,
                shown: post ? [s, post] : [s],
                numbers: post ? [s.number, post.number] : [s.number],
                label: post ? `#${s.number} → #${post.number}` : `#${s.number}`,
                description: s.description || post?.description || "",
                date: s.date,
            };
        })
        .sort((a, b) => b.number - a.number);
}

/** The cleanups that the settings of a configuration have turned on. */
export function cleanups(attrs) {
    return CLEANUPS.filter(([key]) => attrs[key] === "yes").map(([, algorithm]) => algorithm);
}

/** Whether a configuration is on LVM, where snapshots have to be mounted. */
export function isLvm(attrs) {
    return (attrs.FSTYPE ?? "").startsWith("lvm(");
}

function majorMinor(device) {
    return `${(device >>> 8) & 0xfff}:${(device & 0xff) | ((device >>> 12) & 0xfff00)}`;
}

/**
 * Whether the folder of a snapshot, in `device`, has all of the snapshot of what is in `origin`. Some
 * versions of snapperd mount it only for themselves, and then it looks empty. `mounts`: as in
 * /proc/self/mountinfo. `folder`: its path without links. `volume`: the name of a device, from its major:minor.
 */
export function isMounted(mounts, folder, device, origin, number, volume) {
    const from = volume(majorMinor(origin));
    if (!from || volume(majorMinor(device)) !== `${from}--snapshot${number}`)
        return false;
    const plain = target => target?.replace(/\\([0-7]{3})/g, (_, code) => String.fromCharCode(parseInt(code, 8)));
    // What was mounted last hides the others
    const there = mounts.split("\n").map(line => line.split(" ")).findLast(line => plain(line[4]) === folder);
    return there?.[2] === majorMinor(device) && there[3] === "/";
}

function read(path) {
    try {
        return new TextDecoder().decode(GLib.file_get_contents(path)[1]);
    } catch {
        return null;
    }
}

/** The configurations hidden in the sidebar of Checkpoints. */
export function hiddenFile() {
    return Gio.File.new_for_path(GLib.build_filenamev([GLib.get_user_config_dir(), "snapper-gtk", "sidebar.ini"]));
}

/** Their names are the values, numbered: see `save_hidden` in core/src/preferences.rs. */
export function hiddenNames(path) {
    const file = new GLib.KeyFile();
    try {
        file.load_from_file(path, GLib.KeyFileFlags.NONE);
        return file.get_keys("hidden")[0].map(key => file.get_string("hidden", key));
    } catch {
        return []; // nothing was ever hidden
    }
}

/** The name of the error, not what it says: GDBus puts it before the message. */
function remoteName(error) {
    return /^GDBus\.Error:([^:]*)/.exec(error.message)?.[1] ?? "";
}

export function unknownMethod(error) {
    return remoteName(error) === "org.freedesktop.DBus.Error.UnknownMethod";
}

export function denied(error) {
    return ["error.no_permissions", "org.freedesktop.DBus.Error.AccessDenied"].includes(remoteName(error));
}

/** Without the prefix that GDBus puts before the message. */
export function describe(error) {
    const text = error.message.replace(/^GDBus\.Error:[^:]*: ?/, "").trim();
    return text || error.message;
}

/** The last operation asked for with each configuration locked. */
const turns = new Map();

export class Snapper {
    constructor(changed) {
        this._cancellable = new Gio.Cancellable();
        this._signals = Gio.DBus.system.signal_subscribe(NAME, NAME, null, PATH, null,
            Gio.DBusSignalFlags.NONE, () => changed());
    }

    destroy() {
        Gio.DBus.system.signal_unsubscribe(this._signals);
        this._cancellable.cancel();
    }

    _call(method, signature = null, args = [], cancellable = this._cancellable, to = NAME, path = PATH, name = NAME) {
        return new Promise((resolve, reject) => {
            Gio.DBus.system.call(to, path, name, method, signature && new GLib.Variant(signature, args),
                null, Gio.DBusCallFlags.NONE, TIMEOUT, cancellable, (bus, result) => {
                    try {
                        resolve(bus.call_finish(result).recursiveUnpack());
                    } catch (error) {
                        reject(error);
                    }
                });
        });
    }

    /** The snapperd that is running now: another that took its place would not know what this one has locked. */
    async _process() {
        const bus = ["org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus"];
        const owner = () => this._call("GetNameOwner", "(s)", [NAME], null, ...bus);
        const [name] = await owner().catch(async () => {
            await this._call("StartServiceByName", "(su)", [NAME, 0], null, ...bus);
            return owner();
        });
        return name;
    }

    /** In the order of Checkpoints, and whether they are hidden there. */
    async configs() {
        const [list] = await this._call("ListConfigs");
        const hidden = hiddenNames(hiddenFile().get_path());
        const key = name => (name === "root" ? "0" : `1${name}`);
        return list.map(([name, subvolume, attrs]) => ({name, subvolume, attrs, hidden: hidden.includes(name)}))
            .sort((a, b) => (key(a.name) < key(b.name) ? -1 : 1));
    }

    async snapshots(config, to = NAME) {
        const [rows] = await this._call("ListSnapshots", "(s)", [config], this._cancellable, to);
        return parse(rows);
    }

    // What changes something goes on although the extension is turned off meanwhile

    /** Only if the configuration, and the snapshot that is used, still are as they were `shown`. */
    create(config, subvolume, shown, values) {
        return this._locked(config, async to => {
            const used = {[POST]: values.pre, [SINGLE]: values.source}[values.kind];
            const row = shown.find(s => used && s.number === used)?.row;
            if (!await this._same(config, subvolume, to) ||
                used && !(row && (await this.snapshots(config, to)).some(s => s.row === row)))
                return null;
            return this._create(config, values, to);
        });
    }

    async _create(config, {kind, pre, source, readOnly, description, cleanup, userdata}, to) {
        const pairs = Object.entries(userdata).map(([key, value]) => [escape(key), escape(value)]);
        const rest = [escape(description), cleanup, Object.fromEntries(pairs)];
        let call;
        if (kind === PRE)
            call = ["CreatePreSnapshot", "(sssa{ss})", [config, ...rest]];
        else if (kind === POST)
            call = ["CreatePostSnapshot", "(sussa{ss})", [config, pre, ...rest]];
        else if (source === 0 && readOnly) // the usual call, which old versions of snapperd also have
            call = ["CreateSingleSnapshot", "(sssa{ss})", [config, ...rest]];
        else
            call = ["CreateSingleSnapshotV2", "(subssa{ss})", [config, source, readOnly, ...rest]];
        const [number] = await this._call(...call, null, to);
        return number;
    }

    /** Whether that configuration still is the one of `subvolume`: another may have been created with its name. */
    async _same(config, subvolume, to = NAME) {
        const [list] = await this._call("ListConfigs", null, [], null, to);
        return list.some(([name, path]) => name === config && path === subvolume);
    }

    /** Meanwhile no other program can delete, nor use those names and numbers again. It needs the same
     *  permission as what is done. One at a time: snapperd releases it for all those of this connection. */
    _locked(config, work) {
        const mine = (turns.get(config) ?? Promise.resolve()).then(async () => {
            const to = await this._process();
            await this._call("LockConfig", "(s)", [config], null, to);
            try {
                return await work(to);
            } finally {
                await this._call("UnlockConfig", "(s)", [config], null, to).catch(() => {});
            }
        });
        const turn = mine.catch(() => {});
        turns.set(config, turn);
        turn.then(() => turns.get(config) === turn && turns.delete(config));
        return mine;
    }

    /** One before the command and another after it. Returns what the command wrote as errors, or null if
     *  the configuration is another one. */
    async createAround(config, subvolume, {command, description, cleanup, userdata}) {
        if (!await this._same(config, subvolume))
            return null;
        const pairs = Object.entries(userdata).map(([key, value]) => `${key}=${value}`).sort();
        return run(["snapper", "-c", config, "create", "--command", command, "--description", description,
            "--cleanup-algorithm", cleanup, ...(pairs.length ? ["--userdata", pairs.join(",")] : [])]);
    }

    /** Only if the configuration, and all of them, are still as they were `shown`: Snapper gives the number of the last one again.
     *  Returns the numbers of those that are still there, and the error if it failed after deleting some:
     *  snapperd says nothing of those in use. Null if something has changed. */
    delete(config, subvolume, shown) {
        const same = (a, b) => ["number", "kind", "pre", "date", "user"].every(key => a[key] === b[key]);
        return this._locked(config, async to => await this._same(config, subvolume, to)
            ? this._deleteHeld(config, shown, same, to) : null);
    }

    async _deleteHeld(config, shown, same, to) {
        const now = new Set((await this.snapshots(config, to)).map(s => s.row));
        if (!shown.every(s => now.has(s.row)))
            return null;
        let failure = null;
        try {
            await this._call("DeleteSnapshots", "(sau)", [config, shown.map(s => s.number)], null, to);
        } catch (error) {
            failure = error;
        }
        const after = await this.snapshots(config, to).catch(error => {
            throw failure ?? error;
        });
        const left = shown.filter(s => after.some(n => same(s, n))).map(s => s.number);
        if (failure && left.length === shown.length)
            throw failure;
        return {left, failure};
    }

    /** The folder of a snapshot. It is mounted if it was not (LVM), as `snapper mount` does.
     *  Null if it cannot be seen from here, and undefined if it is not the one of `row` anymore (see
     *  `parse`), or that configuration the one of `shownSubvolume`. */
    folder(config, shownSubvolume, {number, row}) {
        return this._locked(config, async to => {
            if (!await this._same(config, shownSubvolume, to) || !(await this.snapshots(config, to)).some(s => s.row === row))
                return undefined;
            return this._folder(config, number, to);
        });
    }

    async _folder(config, number, to) {
        const [[, subvolume, attrs]] = await this._call("GetConfig", "(s)", [config], null, to);
        // On LVM only for a moment until it is checked: a request of the user is only one for
        // everyone, so undoing it could take away that of someone else
        const [path] = await this._call("MountSnapshot", "(sub)", [config, number, !isLvm(attrs)], null, to);
        let file;
        if (isLvm(attrs)) {
            const volume = device => read(`/sys/dev/block/${device}/dm/name`)?.trim();
            let seen = false;
            try {
                // The list of mounts does not have the links of the way to the subvolume
                const real = resolve(unescape(subvolume, true));
                const folder = `${real.replace(/\/$/, "")}/.snapshots/${number}/snapshot`;
                file = Gio.File.new_for_path(folder);
                const device = f => f.query_info("unix::device", Gio.FileQueryInfoFlags.NONE, null)
                    .get_attribute_uint32("unix::device");
                seen = isMounted(read("/proc/self/mountinfo") ?? "", folder, device(file),
                    device(Gio.File.new_for_path(real)), number, volume);
            } catch {
                // Not readable: neither can it be opened
            }
            try {
                if (seen)
                    await this._call("MountSnapshot", "(sub)", [config, number, true], null, to);
            } finally {
                await this._call("UmountSnapshot", "(sub)", [config, number, false], null, to).catch(() => {});
            }
            return seen ? file : null;
        }
        return Gio.File.new_for_path(unescape(path, true));
    }

    /** `snapper cleanup`, which snapperd does not offer. Returns how many snapshots it deleted, or null if
     *  the configuration is another one. It cannot be locked: snapper would be locked out. */
    async clean(config, subvolume, algorithms) {
        const count = async () => new Set((await this.snapshots(config)).map(s => s.number));
        const before = await count();
        for (const algorithm of algorithms) {
            if (!await this._same(config, subvolume))
                return null;
            await run(["snapper", "-c", config, "cleanup", algorithm]);
        }
        const after = await count();
        return [...before].filter(number => !after.has(number)).length;
    }
}

/** Without links. */
function resolve(path) {
    const seen = GLib.canonicalize_filename(path, "/").split("/").filter(Boolean);
    let real = "";
    for (let links = 0; seen.length;) {
        const next = `${real}/${seen.shift()}`;
        let target = null;
        try {
            target = GLib.file_read_link(next);
        } catch {
            // Not a link
        }
        if (target === null) {
            real = next;
            continue;
        }
        if (++links > 40)
            throw new Error(path);
        seen.unshift(...GLib.canonicalize_filename(target, real || "/").split("/").filter(Boolean));
        real = "";
    }
    return real || "/";
}

/** Returns what it writes as errors: only the beginning, as this is the memory of GNOME Shell. */
export async function run(argv, most = 65536) {
    const process = Gio.Subprocess.new(argv,
        Gio.SubprocessFlags.STDOUT_SILENCE | Gio.SubprocessFlags.STDERR_PIPE);
    const step = (object, start, finish) => new Promise((done, fail) => object[start](...[
        ...(start === "read_bytes_async" ? [65536, GLib.PRIORITY_DEFAULT] : []), null, (_, result) => {
            try {
                done(object[finish](result));
            } catch (error) {
                fail(error);
            }
        }]));
    const bytes = [];
    let cut = false;
    for (;;) {
        // Read to the end, or the program would wait
        const chunk = (await step(process.get_stderr_pipe(), "read_bytes_async", "read_bytes_finish")).toArray();
        if (!chunk.length)
            break;
        const part = chunk.subarray(0, most - bytes.length);
        bytes.push(...part);
        cut ||= part.length < chunk.length;
    }
    await step(process, "wait_async", "wait_finish");
    const errors = new TextDecoder().decode(new Uint8Array(bytes)).trim() + (cut ? "\n[...]" : "");
    if (!process.get_successful())
        throw new Error(errors || argv.join(" "));
    return errors;
}
