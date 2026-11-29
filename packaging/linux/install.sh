#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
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

echo "Installing ZeroView to $PREFIX ..."
install -d "$BIN_DIR" "$APP_DIR" "$MIME_DIR"
install -m 0755 "$SCRIPT_DIR/bin/zeroview" "$BIN_DIR/zeroview"

sed "s|^Exec=.*|Exec=$BIN_DIR/zeroview %F|" "$SCRIPT_DIR/share/applications/zeroview.desktop" \
    > "$APP_DIR/zeroview.desktop"
chmod 0644 "$APP_DIR/zeroview.desktop"

install -m 0644 "$SCRIPT_DIR/share/mime/packages/zeroview.xml" "$MIME_DIR/zeroview.xml"

for size in 16 24 32 48 64 128 256 512; do
    src_icon="$SCRIPT_DIR/share/icons/hicolor/${size}x${size}/apps/zeroview.png"
    if [[ -f "$src_icon" ]]; then
        install -d "$ICON_BASE/${size}x${size}/apps"
        install -m 0644 "$src_icon" "$ICON_BASE/${size}x${size}/apps/zeroview.png"
    fi
done

if [[ -f "$SCRIPT_DIR/share/icons/hicolor/scalable/apps/zeroview.svg" ]]; then
    install -d "$ICON_BASE/scalable/apps"
    install -m 0644 "$SCRIPT_DIR/share/icons/hicolor/scalable/apps/zeroview.svg" \
        "$ICON_BASE/scalable/apps/zeroview.svg"
fi

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APP_DIR" || true
fi
if command -v update-mime-database >/dev/null 2>&1; then
    update-mime-database "$SHARE_DIR/mime" || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$ICON_BASE" >/dev/null 2>&1 || true
fi

echo "ZeroView installed successfully!"
echo "Binary: $BIN_DIR/zeroview"
echo "Run 'zeroview' (make sure $BIN_DIR is in your PATH)."
