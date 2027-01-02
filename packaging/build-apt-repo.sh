#!/bin/bash
# Make a signed APT repository with the .deb packages of a folder.
#   packaging/build-apt-repo.sh PACKAGES OUTPUT URL
# PACKAGES: a folder with the .deb of one version. OUTPUT: a new folder, to be served as it is at URL.
# It signs with the only secret key of the GnuPG home (GNUPGHOME), and adds the package
# checkpoints-repository, which tells APT about the repository and its key.
# It needs apt-utils, dpkg-dev and gpg.
set -euo pipefail
umask 022
packages=$(realpath "$1") url=${3%/}
mkdir "$2"
output=$(realpath "$2")
version=$(python3 -B tools/version.py)
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT

mapfile -t keys < <(gpg --batch --with-colons --list-secret-keys | awk -F: '$1 == "sec" { wanted = 1 } $1 == "fpr" && wanted { print $10; wanted = 0 }')
[ "${#keys[@]}" = 1 ] || { echo "One secret key expected; found ${#keys[@]}" >&2; exit 1; }

# The package with the address and the key
name=checkpoints-repository
install -d "$stage/$name/DEBIAN" "$stage/$name/etc/apt/sources.list.d" "$stage/$name/usr/share/keyrings"
install -Dm644 LICENSE "$stage/$name/usr/share/doc/$name/copyright"
gpg --batch --export "${keys[0]}" > "$stage/$name/usr/share/keyrings/checkpoints.gpg"
cat > "$stage/$name/etc/apt/sources.list.d/checkpoints.sources" <<EOF
Types: deb
URIs: $url
Suites: stable
Components: main
Architectures: amd64
Signed-By: /usr/share/keyrings/checkpoints.gpg
EOF
echo /etc/apt/sources.list.d/checkpoints.sources > "$stage/$name/DEBIAN/conffiles"
sed "s/@VERSION@/$version/" packaging/debian-control-repository > "$stage/$name/DEBIAN/control"

mkdir -p "$output/pool"
cp "$packages"/*.deb "$output/pool/"
dpkg-deb --root-owner-group --build "$stage/$name" "$output/pool/${name}_${version}_all.deb"
# Always at the same address, for the first time
cp "$output/pool/${name}_${version}_all.deb" "$output/$name.deb"

cd "$output"
index=dists/stable/main/binary-amd64
mkdir -p "$index"
apt-ftparchive --arch amd64 packages pool > "$index/Packages"
gzip -9nk "$index/Packages"
apt-ftparchive -o APT::FTPArchive::Release::Origin=Checkpoints -o APT::FTPArchive::Release::Label=Checkpoints \
    -o APT::FTPArchive::Release::Suite=stable -o APT::FTPArchive::Release::Codename=stable \
    -o APT::FTPArchive::Release::Components=main -o APT::FTPArchive::Release::Architectures=amd64 \
    release dists/stable > "$stage/Release"
mv "$stage/Release" dists/stable/Release
gpg --batch --yes --local-user "${keys[0]}" --clearsign --output dists/stable/InRelease dists/stable/Release
gpg --batch --yes --local-user "${keys[0]}" --armor --detach-sign --output dists/stable/Release.gpg dists/stable/Release
grep '^Package:' "$index/Packages"
