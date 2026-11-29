#!/bin/sh
# Installs Soft Souls Saver for the current user (no root needed):
#   ~/.local/bin/saveui and savectl
#   ~/.local/share/applications/io.github.aparke15.SoftSoulsSaver.desktop
#   ~/.local/share/icons/hicolor/{256x256,scalable}/apps/io.github.aparke15.SoftSoulsSaver.*
#
# Usage: ./install.sh            install or update
#        ./install.sh --uninstall remove those files (your backups and settings stay)
set -eu

APP_ID=io.github.aparke15.SoftSoulsSaver
HERE=$(cd "$(dirname "$0")" && pwd)
BIN=${XDG_BIN_HOME:-$HOME/.local/bin}
DATA=${XDG_DATA_HOME:-$HOME/.local/share}

files="$BIN/saveui $BIN/savectl $DATA/applications/$APP_ID.desktop \
$DATA/icons/hicolor/256x256/apps/$APP_ID.png $DATA/icons/hicolor/scalable/apps/$APP_ID.svg"

if [ "${1:-}" = "--uninstall" ]; then
    for file in $files; do rm -f "$file"; done
    echo "Removed Soft Souls Saver. Backups and settings were left in place."
    exit 0
fi

mkdir -p "$BIN" "$DATA/applications" "$DATA/icons/hicolor/256x256/apps" "$DATA/icons/hicolor/scalable/apps"
install -m 755 "$HERE/saveui" "$HERE/savectl" "$BIN/"
# Quoted so a home folder with spaces works.
sed "s|^Exec=saveui$|Exec=\"$BIN/saveui\"|" "$HERE/share/applications/$APP_ID.desktop" > "$DATA/applications/$APP_ID.desktop"
install -m 644 "$HERE/share/icons/hicolor/256x256/apps/$APP_ID.png" "$DATA/icons/hicolor/256x256/apps/"
install -m 644 "$HERE/share/icons/hicolor/scalable/apps/$APP_ID.svg" "$DATA/icons/hicolor/scalable/apps/"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$DATA/applications" || true
echo "Installed Soft Souls Saver to $BIN. Launch it from your app menu or run saveui."
case ":$PATH:" in *":$BIN:"*) ;; *) echo "Note: $BIN is not on your PATH (only matters for savectl)." ;; esac
