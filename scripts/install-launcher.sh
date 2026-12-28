#!/bin/sh
# Adds the program to the applications menu of this user, with its icon.
# "install-launcher.sh remove" takes it out again. Needs no root.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
data=${XDG_DATA_HOME:-$HOME/.local/share}
id=io.github.karan_aithal.kosh
entry=$data/applications/$id.desktop
# As it was called before.
old=$data/applications/filemanager-dev.desktop
# An old icon cache hides icons added or removed after it was made.
refresh_icons() {
    d=$data/icons/hicolor
    [ -d "$d" ] || return 0
    touch "$d"
    if [ -f "$d/icon-theme.cache" ] && command -v gtk-update-icon-cache >/dev/null; then
        gtk-update-icon-cache -q -f -t "$d" || echo "Could not refresh the icon cache." >&2
    fi
}
if [ "${1:-}" = remove ]; then
    rm -f "$entry" "$old" "$data"/icons/hicolor/*/apps/filemanager-dev*.png \
        "$data/icons/hicolor/scalable/apps/$id.svg"
    refresh_icons
    echo "Removed."
    exit
fi
[ -x "$here/target/release/app" ] || { echo "Build it first: cargo build --release" >&2; exit 1; }
icon=filemanager-dev
for s in 32 48 128 256; do
    # The pictures are not in the public source.
    [ -f "$here/crates/app/icons/${s}x$s/apps/filemanager-dev.png" ] || { icon=$id; break; }
    install -Dm644 "$here/crates/app/icons/${s}x$s/apps/filemanager-dev.png" \
        "$data/icons/hicolor/${s}x$s/apps/filemanager-dev.png"
done
install -Dm644 "$here/packaging/$id.svg" "$data/icons/hicolor/scalable/apps/$id.svg"
refresh_icons
mkdir -p "$data/applications"
rm -f "$old"
cat >"$entry" <<END
[Desktop Entry]
Type=Application
Name=Kosh
Comment=Browse and organise files
Exec="$here/target/release/app" %u
Icon=$icon
Terminal=false
Categories=System;FileManager;
StartupWMClass=$id
END
echo "Installed: $entry"
[ "$icon" = "$id" ] || echo "An icon chosen in the settings is used here from the next start of the program on."
