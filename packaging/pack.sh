#!/bin/sh
# Builds the program and packs it: pack.sh <folder for the result>. Called by build-deb.sh.
# Beside the package it puts the list of the libraries in it and that of the tools used.
# Has to run on Ubuntu 22.04: a program built on a newer system does not start on this one.
set -eu
. /etc/os-release
[ "$VERSION_ID" = 22.04 ] || { echo "This is $PRETTY_NAME, not Ubuntu 22.04." >&2; exit 1; }
out=$(cd "$1" && pwd)
cd "$(dirname "$0")/.."
id=io.github.karan_aithal.kosh
who="The Kosh developers <80283010+karan-aithal@users.noreply.github.com>"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
arch=$(dpkg --print-architecture)
: "${SOURCE_DATE_EPOCH:=$(date +%s)}"
export SOURCE_DATE_EPOCH CARGO_INCREMENTAL=0
target=${CARGO_TARGET_DIR:-$PWD/target}

# No names of folders of the computer it was built on.
cargo=${CARGO_HOME:-$HOME/.cargo}
export RUSTFLAGS="--remap-path-prefix=$cargo=/cargo --remap-path-prefix=$PWD=/kosh"
export CFLAGS="-ffile-prefix-map=$cargo=/cargo -ffile-prefix-map=$PWD=/kosh"
cargo build --locked --release --bins

root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
chmod 755 "$root"
doc=$root/usr/share/doc/kosh
# The helpers are looked for beside the program itself, so all four stay together.
install -d "$root/usr/bin" "$root/usr/lib/kosh" "$root/usr/share/man/man1" "$doc" "$root/DEBIAN"
install -m755 "$target/release/app" "$root/usr/lib/kosh/kosh"
for b in worker classify askpass; do
    install -m755 "$target/release/$b" "$root/usr/lib/kosh/$b"
done
strip --strip-unneeded "$root"/usr/lib/kosh/*
ln -s ../lib/kosh/kosh "$root/usr/bin/kosh"
install -Dm644 packaging/$id.desktop -t "$root/usr/share/applications"
install -Dm644 packaging/$id.metainfo.xml -t "$root/usr/share/metainfo"
install -Dm644 packaging/$id.svg -t "$root/usr/share/icons/hicolor/scalable/apps"
gzip -9n <packaging/kosh.1 >"$root/usr/share/man/man1/kosh.1.gz"

python3 packaging/licences.py | gzip -9n >"$doc/licences.gz"
cat >"$doc/copyright" <<END
Kosh, https://github.com/karan-aithal/kosh
Copyright 2026 The Kosh developers

This program is free software: you can redistribute it and/or modify it under
the terms of the GNU General Public License as published by the Free Software
Foundation, either version 3 of the License, or (at your option) any later
version. The text is in /usr/share/common-licenses/GPL-3.

Other programs and pictures are built into it. Their licences are in
licences.gz beside this file.
END
{
    echo "kosh ($version) jammy; urgency=medium"
    echo
    echo "  * See https://github.com/karan-aithal/kosh/blob/main/CHANGES.md"
    echo
    echo " -- $who  $(date -uRd "@$SOURCE_DATE_EPOCH")"
} | gzip -9n >"$doc/changelog.gz"
find "$root/usr" -type f ! -path '*/lib/kosh/*' -exec chmod 644 {} +

# What the programs are linked with, asked of the system it is built on.
work=$(mktemp -d)
trap 'rm -rf "$root" "$work"' EXIT
mkdir "$work/debian"
printf 'Source: kosh\n\nPackage: kosh\nArchitecture: any\n' >"$work/debian/control"
needs=$(cd "$work" && dpkg-shlibdeps -O "$root"/usr/lib/kosh/* | sed -n 's/^shlibs:Depends=//p')
cat >"$root/DEBIAN/control" <<END
Package: kosh
Version: $version
Architecture: $arch
Maintainer: $who
Installed-Size: $(du -sk --apparent-size "$root/usr" | cut -f1)
Depends: $needs, bubblewrap, librsvg2-common
Recommends: openssh-client, glib-networking, gvfs, curl, gnome-keyring | org.freedesktop.secrets, ffmpeg
Suggests: restic, openssh-sftp-server
Section: utils
Priority: optional
Homepage: https://github.com/karan-aithal/kosh
Description: file manager for this computer and for servers
 Kosh shows folders side by side and in tabs, with a terminal that follows
 the folder. It searches by name and inside files, opens folders on servers
 over SSH and WebDAV, and can undo what it did to files on this computer.
 .
 It has tools for renaming many files, finding duplicates, comparing folders
 and encrypted backup. Suggestions for sorting files are made on this computer
 and carried out only after they have been ticked.
 .
 It sends nothing anywhere by itself.
END
(cd "$root" && find usr -type f -print0 | LC_ALL=C sort -z | xargs -0 md5sum >DEBIAN/md5sums)
chmod 644 "$root"/DEBIAN/*
find "$root" -newermt "@$SOURCE_DATE_EPOCH" -exec touch -hd "@$SOURCE_DATE_EPOCH" {} +
python3 packaging/sbom.py "$version" >"$out/kosh_$version.cdx.json"
{ rustc -V; dpkg-query -W; } >"$out/kosh_${version}_built-with.txt"
dpkg-deb --root-owner-group -Zxz --build "$root" "$out/kosh_${version}_$arch.deb"

newest=$(objdump -T "$root"/usr/lib/kosh/* | grep -oE 'GLIBC_[0-9.]+' | sort -V | tail -1)
echo "newest glibc symbol: $newest"
[ "$(printf '%s\nGLIBC_2.35\n' "$newest" | sort -V | tail -1)" = GLIBC_2.35 ]
if grep -alF -e "$cargo" -e "$PWD" "$root"/usr/lib/kosh/*; then
    echo "names of folders of this computer are in there" >&2
    exit 1
fi
