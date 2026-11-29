#!/usr/bin/env bash
set -euo pipefail

PREFIX="${PREFIX:-$HOME/.local}"
if [[ "${1:-}" == "--system" ]]; then
    PREFIX="/usr/local"
elif [[ "${1:-}" == "--prefix" && -n "${2:-}" ]]; then
    PREFIX="$2"
fi

BIN_DIR="$PREFIX/bin"
SHARE_DIR="$PREFIX/share"
APP_DIR="$SHARE_DIR/applications"
MIME_DIR="$SHARE_DIR/mime/packages"
ICON_BASE="$SHARE_DIR/icons/hicolor"

echo "Uninstalling ZeroView from $PREFIX ..."
rm -f "$BIN_DIR/zeroview"
rm -f "$APP_DIR/zeroview.desktop"
rm -f "$MIME_DIR/zeroview.xml"

for size in 16 24 32 48 64 128 256 512; do
    rm -f "$ICON_BASE/${size}x${size}/apps/zeroview.png"
done
rm -f "$ICON_BASE/scalable/apps/zeroview.svg"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APP_DIR" || true
fi
if command -v update-mime-database >/dev/null 2>&1; then
    update-mime-database "$SHARE_DIR/mime" || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$ICON_BASE" >/dev/null 2>&1 || true
fi

echo "ZeroView uninstalled."
