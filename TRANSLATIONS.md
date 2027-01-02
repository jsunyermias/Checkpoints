# Translation guide

[README](README.md) · [User guide](docs/GUIDE.md) · [Screenshots](docs/SCREENSHOTS.md) · [Reference](docs/DETAILS.md) · [Architecture](docs/ARCHITECTURE.md) · [Security](SECURITY.md) · **Translations** · [Contributing](CONTRIBUTING.md)

---

English is the source language and fallback. The application loads only external
GNU Gettext binary catalogs (.mo) when the selected language requires them.
The .po and .pot files are translation sources, not runtime resources.
There is no network access, locale download or embedded translation catalog.
The GTK application continues to run unprivileged.

## Catalog location

`make translations` writes `build/locale`. The installation includes all
catalogs under `$LOCALEDIR` (normally `/usr/local/share/locale` or
`/usr/share/locale`). A user can override a catalog in this location:

```text
${XDG_CONFIG_HOME:-$HOME/.config}/snapper-gtk/
├── language
└── locales/
    └── fr/
        └── LC_MESSAGES/
            └── snapper-gtk.mo
```

Language names are normalized (for example fr_FR.UTF-8 becomes fr-fr).
The app first attempts the exact regional variant, then the parent language.
Set Language → System language to follow GLib's system language preferences,
or choose English or a valid installed catalog. The selected ID is written
to the language file; it is applied at next launch. This avoids disrupting
an ongoing operation. Missing or unreadable catalogs and missing translations
fall back to English; an available parent catalog may be used first.

GTK's own native UI and system authentication dialogs continue to use their
system-defined locale; external program output and backend protocol diagnostics
are not automatically translated by the application language preference. The
application name in the desktop launcher and AppStream metadata is translated in
data/*.desktop and data/*.metainfo.xml; tools/build-languages.py checks that it
matches each catalog.

## Install a catalog

From this source directory, with GNU Gettext installed (French as an example):

```sh
CONFIG="${XDG_CONFIG_HOME:-$HOME/.config}/snapper-gtk"
install -d "$CONFIG/locales/fr/LC_MESSAGES"
msgfmt --check -o "$CONFIG/locales/fr/LC_MESSAGES/snapper-gtk.mo" po/fr.po
```

Installing a user override requires no administrator permissions.
Restart the application to see it in the Language menu.

## Add or update a translation

```sh
python3 tools/update-pot.py --domain snapper-gtk
msginit --no-translator --locale=nl --input=po/snapper-gtk.pot --output-file=po/nl.po
# Edit po/nl.po and set the appropriate Plural-Forms header.
# Translate the message with context "language autonym" into the language's
# native name (for instance Nederlands).
# Add Name[nl], GenericName[nl], Comment[nl] and Keywords[nl] to data/*.desktop, and
# Name[nl] to each of its actions, with the text of the catalog. The keywords also keep
# Checkpoints and the terms in English. Add <name xml:lang="nl"> to data/*.metainfo.xml and a
# translated <description> and <message xml:lang="nl"> to data/*.policy.in.
msgmerge --update po/nl.po po/snapper-gtk.pot
CONFIG="${XDG_CONFIG_HOME:-$HOME/.config}/snapper-gtk"
install -d "$CONFIG/locales/nl/LC_MESSAGES"
msgfmt --check -o "$CONFIG/locales/nl/LC_MESSAGES/snapper-gtk.mo" po/nl.po
```

Use UTF-8. Preserve all named placeholders, including their spelling and
braces. They may be reordered. Never translate command flags, protocol
tokens, paths, raw subprocess output or configuration keys. Use tr for
literal UI messages, mark for static UI tables, trc for context, trf! for
named formatting, and trn / trnf! for plural forms. Translate shortcut labels with
tr and leave the accelerator strings unchanged.

The extractor reads those calls in `src/` and `core/src/`, and `tr("…")` / `trn("…", "…", n)` in
`extension/`; use literal English source strings, with double quotes in JavaScript.
Ship compiled .mo catalogs alongside the application. Keep .po files in the source tree.

## Consistency

- Use one word for each concept in the whole catalog and in the Polkit policy: snapshot,
  configuration, subvolume, folder, restore, roll back. Look for the existing one before
  translating a new message.
- In a new message, never copy the English text into msgstr to complete the catalog: that hides that
  it is missing. `tools/build-languages.py` fails if a text is the same as in English
  in more than half of the languages. For words that really are the same everywhere, add
  them to its `SHARED` list.
- Messages about deleting, restoring and rolling back have to say exactly what is lost and what
  is kept. If in doubt, prefer a longer and clear text.

> [!TIP]
> AI agents wrote most of the catalogs. Corrections by people who speak the language are
> very welcome, also of a single text.

## Checkpoints Extension

The extension has no catalogs of its own: it uses those of the application, copied when it is
packaged or installed from About. It follows the language of the session, not the one chosen in
Checkpoints. The description in `extension/metadata.json` is only in English.

## Acceptance checks

- cargo test --locked and cargo build --release --locked
- Start with no config/catalog: application text is English.
- Install a catalog; a matching system locale (for example fr_FR) should choose it.
- Select English and restart; select another language and restart.
- Select system language and restart; test a missing regional catalog.
- Remove or corrupt a catalog and check the fallback; check a missing msgid.
- Check zero, one and several items, reordered placeholders, narrow layouts
  and keyboard shortcuts.
- In a disposable test environment, check all destructive-operation warnings
  and confirm that language selection never changes command arguments.
