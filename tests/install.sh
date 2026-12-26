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
# What the extension imports of its own
(cd extension && grep -ho 'from "\./[^"]*"' *.js) | cut -d'"' -f2 | sort -u | while read -r module; do
    [ -f "build/extension/checkpoints@jsunyermias.github.io/$module" ] || { echo "The extension lacks $module" >&2; exit 1; }
done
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
