#!/bin/bash
# What `make install` and `make install-extension` leave, and that they fail if something cannot be
# copied. In a temporary folder: nothing is installed. After `make`.
set -euo pipefail
unset LIBEXECDIR LOCALEDIR DATADIR BINDIR
cd "$(dirname "$0")/.."
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
make PROFILE=debug PREFIX=/usr all extension >/dev/null
install() { make "$1" PROFILE=debug PREFIX=/usr DESTDIR="$stage/$2" >/dev/null 2>&1; }

install install good
(cd "$stage/good" && find . -type f | sed 's|^\.||') | packaging/check-files.sh /usr/libexec
install install-extension good
diff -r build/extension/checkpoints@jsunyermias.github.io "$stage/good/usr/share/gnome-shell/extensions/checkpoints@jsunyermias.github.io"
# To a relative folder, and an extension that lacks one of its files
(cd "$stage" && make -C "$OLDPWD" install-extension PROFILE=debug PREFIX=/usr DESTDIR="build/relative-$$" >/dev/null)
diff -r build/extension/checkpoints@jsunyermias.github.io "build/relative-$$/usr/share/gnome-shell/extensions/checkpoints@jsunyermias.github.io"
rm -rf "build/relative-$$"
mkdir "$stage/tree"
cp -R Makefile LICENSE Cargo.toml core extension po tools data src "$stage/tree"
for file in snapper.js extension.js prefs.js schemas/gschemas.compiled stylesheet-light.css icons/checkpoints-symbolic.svg; do
    mv "$stage/tree/extension/$file" "$stage/moved"
    for target in extension install-extension; do
        if make -C "$stage/tree" "$target" DESTDIR="$stage/part" >/dev/null 2>&1; then echo "make $target did not notice that $file is missing" >&2; exit 1; fi
    done
    mv "$stage/moved" "$stage/tree/extension/$file"
done
for line in 'import {x} from "./extra.js";' "import {x} from './extra.js';" 'import "./extra.js";'; do
    echo "$line" >> "$stage/tree/extension/dialogs.js"
    if make -C "$stage/tree" extension >/dev/null 2>&1; then echo "make extension did not notice that this is missing: $line" >&2; exit 1; fi
    cp extension/dialogs.js "$stage/tree/extension"
done
echo 'msgid "' >> "$stage/tree/po/es.po"
if make -C "$stage/tree" translations >/dev/null 2>&1; then echo "make translations did not notice a wrong catalog" >&2; exit 1; fi
diff -r build/locale "$stage/tree/build/locale" # the previous ones stay
cp po/es.po "$stage/tree/po"
rm "$stage/tree/src/companion.rs"
if make -C "$stage/tree" extension >/dev/null 2>&1; then echo "make extension did not notice that its list is missing" >&2; exit 1; fi
install uninstall good
install uninstall-extension good
[ -z "$(find "$stage/good" -type f)" ] || { echo "Not removed: $(find "$stage/good" -type f)" >&2; exit 1; }

# A file where there should be a folder
mkdir -p "$stage/bad/usr/share"
touch "$stage/bad/usr/share/gnome-shell" "$stage/bad/usr/share/locale"
for target in install install-extension; do
    if install "$target" bad; then echo "make $target did not notice the failure" >&2; exit 1; fi
done
echo "install: OK"
