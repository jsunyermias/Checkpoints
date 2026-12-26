#!/bin/bash
# Reads the list of files of a package of the application and says what it lacks. The argument is
# the folder of the administrator helper, which depends on the distribution.
set -euo pipefail
cd "$(dirname "$0")/.."
id=io.github.jsunyermias.Checkpoints
wanted() {
    printf '%s\n' /usr/bin/snapper-gtk "$1/checkpoints-admin" \
        "/usr/share/polkit-1/actions/$id.admin.policy" \
        "/usr/share/applications/$id.desktop" "/usr/share/metainfo/$id.metainfo.xml"
    (cd data/icons && find hicolor -type f -printf '/usr/share/icons/%p\n')
    for catalog in po/*.po; do
        echo "/usr/share/locale/$(basename "$catalog" .po)/LC_MESSAGES/snapper-gtk.mo"
    done
}
missing=$(comm -23 <(wanted "$1" | sort) <(sort))
[ -z "$missing" ] || { printf 'Missing from the package:\n%s\n' "$missing" >&2; exit 1; }
