#!/bin/bash
# Build the .deb packages from this tree, the application and its extension: make, make install
# into a staging directory, then dpkg-deb with packaging/debian-control*. Run from the top folder.
set -euo pipefail
umask 022
version=$(python3 -B tools/version.py)
arch=$(dpkg --print-architecture)
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
make PREFIX=/usr LIBEXECDIR=/usr/libexec LOCALEDIR=/usr/share/locale
make install PREFIX=/usr LIBEXECDIR=/usr/libexec LOCALEDIR=/usr/share/locale DESTDIR="$stage/app"
make extension
make install-extension PREFIX=/usr DESTDIR="$stage/extension"
mkdir -p dist

# package NAME FOLDER ARCHITECTURE CONTROL
package() {
    install -Dm644 LICENSE "$2/usr/share/doc/$1/copyright"
    mkdir -p "$2/DEBIAN"
    sed -e "s/@VERSION@/$version/" -e "s/@ARCH@/$3/" "$4" > "$2/DEBIAN/control"
    echo "Installed-Size: $(du -sk --exclude=DEBIAN "$2" | cut -f1)" >> "$2/DEBIAN/control"
    chmod 755 "$2" "$2/DEBIAN"
    dpkg-deb --root-owner-group --build "$2" "dist/$1_${version}_$3.deb"
}
package checkpoints "$stage/app" "$arch" packaging/debian-control
package checkpoints-extension "$stage/extension" all packaging/debian-control-extension
