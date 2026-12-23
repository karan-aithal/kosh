#!/bin/sh
# Adds the program to the applications menu of this user, with its icon.
# "install-launcher.sh remove" takes it out again. Needs no root.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
data=${XDG_DATA_HOME:-$HOME/.local/share}
entry=$data/applications/filemanager-dev.desktop
if [ "${1:-}" = remove ]; then
    rm -f "$entry" "$data"/icons/hicolor/*/apps/filemanager-dev*.png
    echo "Removed."
    exit
fi
[ -x "$here/target/release/app" ] || { echo "Build it first: cargo build --release" >&2; exit 1; }
icon=filemanager-dev
for s in 32 48 128 256; do
    # The pictures are not in the public source.
    [ -f "$here/crates/app/icons/${s}x$s/apps/filemanager-dev.png" ] || { icon=system-file-manager; break; }
    install -Dm644 "$here/crates/app/icons/${s}x$s/apps/filemanager-dev.png" \
        "$data/icons/hicolor/${s}x$s/apps/filemanager-dev.png"
done
mkdir -p "$data/applications"
cat >"$entry" <<END
[Desktop Entry]
Type=Application
Name=File Manager (development)
Comment=Browse and organise files
Exec="$here/target/release/app"
Icon=$icon
Terminal=false
Categories=System;FileManager;
StartupWMClass=filemanager-dev
END
echo "Installed: $entry"
[ "$icon" = system-file-manager ] || echo "An icon chosen in the settings is used here from the next start of the program on."
