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

/** snapperd sends the bytes that are not ASCII as \xNN, and a backslash as two. */
export function unescape(text) {
    const bytes = [];
    for (const [part] of text.matchAll(/\\x[0-9a-fA-F]{2}|\\\\|[^\\]+|\\/g)) {
        if (part.startsWith("\\x") && part.length === 4)
            bytes.push(parseInt(part.slice(2), 16));
        else
            bytes.push(...new TextEncoder().encode(part === "\\\\" ? "\\" : part));
    }
    return new TextDecoder().decode(new Uint8Array(bytes));
}

export function escape(text) {
    return text.replaceAll("\\", "\\\\");
}

/** The answer of ListSnapshots, without the current system. */
export function parse(rows) {
    return rows.filter(([number]) => number !== 0).map(([number, kind, pre, date, , description]) =>
        ({number, kind, pre, date, description: unescape(description).trim()}));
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
 * /proc/self/mountinfo. `volume`: the name of a device, from its major:minor.
 */
export function isMounted(mounts, device, origin, number, volume) {
    const from = volume(majorMinor(origin));
    if (!from || volume(majorMinor(device)) !== `${from}--snapshot${number}`)
        return false;
    const there = mounts.split("\n").map(line => line.split(" ")).filter(([, , id, , target]) =>
        id === majorMinor(device) && target?.endsWith(`/.snapshots/${number}/snapshot`));
    return there.at(-1)?.[3] === "/";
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

/** Their names are the values, numbered: see `save_hidden` in src/sidebar.rs. */
export function hiddenNames(path) {
    const file = new GLib.KeyFile();
    try {
        file.load_from_file(path, GLib.KeyFileFlags.NONE);
        return file.get_keys("hidden")[0].map(key => file.get_string("hidden", key));
    } catch {
        return []; // nothing was ever hidden
    }
}

export function unknownMethod(error) {
    return /UnknownMethod/.test(error.message);
}

export function denied(error) {
    return /no_permissions|AccessDenied/.test(error.message);
}

/** Without the prefix that GDBus puts before the message. */
export function describe(error) {
    const text = error.message.replace(/^GDBus\.Error:[^:]*: ?/, "").trim();
    return text || error.message;
}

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

    _call(method, signature = null, args = [], cancellable = this._cancellable) {
        return new Promise((resolve, reject) => {
            Gio.DBus.system.call(NAME, PATH, NAME, method, signature && new GLib.Variant(signature, args),
                null, Gio.DBusCallFlags.NONE, TIMEOUT, cancellable, (bus, result) => {
                    try {
                        resolve(bus.call_finish(result).recursiveUnpack());
                    } catch (error) {
                        reject(error);
                    }
                });
        });
    }

    /** In the order of Checkpoints, and whether they are hidden there. */
    async configs() {
        const [list] = await this._call("ListConfigs");
        const hidden = hiddenNames(hiddenFile().get_path());
        const key = name => (name === "root" ? "0" : `1${name}`);
        return list.map(([name, subvolume, attrs]) => ({name, subvolume, attrs, hidden: hidden.includes(name)}))
            .sort((a, b) => (key(a.name) < key(b.name) ? -1 : 1));
    }

    async snapshots(config) {
        const [rows] = await this._call("ListSnapshots", "(s)", [config]);
        return parse(rows);
    }

    // What changes something goes on although the extension is turned off meanwhile

    async create(config, {kind, pre, source, readOnly, description, cleanup, userdata}) {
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
        const [number] = await this._call(...call, null);
        return number;
    }

    /** One before the command and another after it. Returns what the command wrote as errors. */
    createAround(config, {command, description, cleanup, userdata}) {
        const pairs = Object.entries(userdata).map(([key, value]) => `${key}=${value}`).sort();
        return run(["snapper", "-c", config, "create", "--command", command, "--description", description,
            "--cleanup-algorithm", cleanup, ...(pairs.length ? ["--userdata", pairs.join(",")] : [])]);
    }

    /** Returns those that are still there: snapperd says nothing of those in use. */
    async delete(config, numbers) {
        await this._call("DeleteSnapshots", "(sau)", [config, numbers], null);
        const left = new Set((await this.snapshots(config)).map(s => s.number));
        return numbers.filter(number => left.has(number));
    }

    /** The folder of a snapshot. It is mounted if it was not (LVM), as `snapper mount` does.
     *  Null if it cannot be seen from here. */
    async folder(config, number) {
        const [[, subvolume, attrs]] = await this._call("GetConfig", "(s)", [config]);
        // On LVM only for a moment until it is checked: a request of the user is only one for
        // everyone, so undoing it could take away that of someone else
        const [path] = await this._call("MountSnapshot", "(sub)", [config, number, !isLvm(attrs)]);
        const file = Gio.File.new_for_path(unescape(path));
        if (isLvm(attrs)) {
            const volume = device => read(`/sys/dev/block/${device}/dm/name`)?.trim();
            let seen = false;
            try {
                const device = f => f.query_info("unix::device", Gio.FileQueryInfoFlags.NONE, null)
                    .get_attribute_uint32("unix::device");
                seen = isMounted(read("/proc/self/mountinfo") ?? "", device(file),
                    device(Gio.File.new_for_path(unescape(subvolume))), number, volume);
            } catch {
                // Not readable: neither can it be opened
            }
            try {
                if (seen)
                    await this._call("MountSnapshot", "(sub)", [config, number, true]);
            } finally {
                await this._call("UmountSnapshot", "(sub)", [config, number, false], null).catch(() => {});
            }
            if (!seen)
                return null;
        }
        return file;
    }

    /** `snapper cleanup`, which snapperd does not offer. Returns how many snapshots it deleted. */
    async clean(config, algorithms) {
        const count = async () => new Set((await this.snapshots(config)).map(s => s.number));
        const before = await count();
        for (const algorithm of algorithms)
            await run(["snapper", "-c", config, "cleanup", algorithm]);
        const after = await count();
        return [...before].filter(number => !after.has(number)).length;
    }
}

function run(argv) {
    const process = Gio.Subprocess.new(argv,
        Gio.SubprocessFlags.STDOUT_SILENCE | Gio.SubprocessFlags.STDERR_PIPE);
    return new Promise((resolve, reject) => {
        process.communicate_utf8_async(null, null, (_, result) => {
            try {
                const [, , errors] = process.communicate_utf8_finish(result);
                if (!process.get_successful())
                    throw new Error(errors.trim() || argv.join(" "));
                resolve(errors.trim());
            } catch (error) {
                reject(error);
            }
        });
    });
}
