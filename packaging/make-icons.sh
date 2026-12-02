#!/usr/bin/env bash
# Regenerate every icon size from the single SVG source.
#
# One source, one look: the tray, the launcher and the taskbar all end up with
# the same image. They used to differ — the tray showed Tauri's default logo
# while the .desktop files pointed at the stock "drive-harddisk" theme icon.
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ICONS="$REPO_DIR/gui/src-tauri/icons"
SRC="$ICONS/icon.svg"

render() { rsvg-convert -w "$1" -h "$1" "$SRC" -o "$2"; }

render 32  "$ICONS/32x32.png"
render 128 "$ICONS/128x128.png"
render 256 "$ICONS/128x128@2x.png"
render 512 "$ICONS/icon.png"

# Windows store assets, named by Tauri's convention.
for size in 30 44 71 89 107 142 150 284 310; do
    render "$size" "$ICONS/Square${size}x${size}Logo.png"
done
render 50 "$ICONS/StoreLogo.png"

magick "$ICONS/icon.png" -define icon:auto-resize=256,128,64,48,32,16 "$ICONS/icon.ico"
magick "$ICONS/icon.png" -resize 512x512 "$ICONS/icon.icns"

# Failure variant for the tray: same icon with a red dot, so a failed backup is
# visible in the panel without opening anything.
magick "$ICONS/icon.png" \
    -fill '#d93025' -stroke '#ffffff' -strokewidth 14 \
    -draw 'circle 372,372 372,300' \
    "$ICONS/tray-error.png"

echo "Đã sinh lại icon từ $SRC"
