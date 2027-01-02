#!/bin/bash
# Build the .deb packages from this tree, the application and its extension: make, make install
# into a staging directory, then dpkg-deb with packaging/debian-control*. Run from the top folder.
# With the argument `tray`, only the panels of the system tray, as the one with Qt needs newer libraries.
set -euo pipefail
umask 022
version=$(python3 -B tools/version.py)
arch=$(dpkg --print-architecture)
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir -p dist

# package NAME FOLDER ARCHITECTURE CONTROL [LIBRARIES]
package() {
    install -Dm644 LICENSE "$2/usr/share/doc/$1/copyright"
    mkdir -p "$2/DEBIAN"
    sed -e "s/@VERSION@/$version/" -e "s/@ARCH@/$3/" -e "s/@SHLIBS@/${5:-}/" "$4" > "$2/DEBIAN/control"
    echo "Installed-Size: $(du -sk --exclude=DEBIAN "$2" | cut -f1)" >> "$2/DEBIAN/control"
    chmod 755 "$2" "$2/DEBIAN"
    dpkg-deb --root-owner-group --build "$2" "dist/$1_${version}_$3.deb"
}

if [ "${1:-}" = tray ]; then
    mkdir "$stage/debian"
    touch "$stage/debian/control"
    for kit in qt gtk; do
        make "check-tray-$kit"
        make "install-tray-$kit" LIBEXECDIR=/usr/libexec DESTDIR="$stage/$kit"
        strip "$stage/$kit/usr/libexec/checkpoints-tray-$kit"
        libraries=$(cd "$stage" && dpkg-shlibdeps -O "$kit/usr/libexec/checkpoints-tray-$kit" | sed -n 's/^shlibs:Depends=//p')
        test -n "$libraries"
        package "checkpoints-tray-$kit" "$stage/$kit" "$arch" "packaging/debian-control-tray-$kit" "$libraries"
    done
    exit
fi

make PREFIX=/usr LIBEXECDIR=/usr/libexec LOCALEDIR=/usr/share/locale
make install PREFIX=/usr LIBEXECDIR=/usr/libexec LOCALEDIR=/usr/share/locale DESTDIR="$stage/app"
make extension
make install-extension PREFIX=/usr DESTDIR="$stage/extension"
package checkpoints "$stage/app" "$arch" packaging/debian-control
package checkpoints-extension "$stage/extension" all packaging/debian-control-extension
