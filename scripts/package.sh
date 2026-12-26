#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

TARGET="auto"
FORMATS=()
ARCH="auto"
VERSION=""
OUT_DIR=""
SKIP_BUILD=0
RUN_TESTS=0
OFFLINE=0
SKIP_SYMBOLS=0

usage() {
    cat <<'EOF'
ZeroView cross-platform installer packaging script

Usage:
  ./scripts/package.sh [options]

Options:
  --target <auto|macos|linux|windows|all>   Target platform (default: auto)
  --format <fmt>                            Package format (repeatable or comma-separated):
                                              macOS: all, dmg, app, zip
                                              Linux: all, deb, appimage, tar.gz, rpm
                                              Windows: all, native, inno, msi, zip
  --arch <auto|x86_64|aarch64|universal>    Target architecture (default: auto; macOS supports universal)
  --version <ver>                           Override package version (default: workspace Cargo.toml)
  --out-dir <dir>                           Output directory (default: ./dist)
  --skip-build                              Package existing release binary without rebuilding
  --run-tests                               Run headless workspace unit tests before packaging
  --offline                                 Pass --offline to cargo
  --skip-symbols                            Skip archiving debug symbols under <out-dir>/symbols
  -h, --help                                Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --target)
            TARGET="${2:-}"
            shift 2
            ;;
        --format)
            IFS=',' read -ra _parts <<< "${2:-}"
            for p in ${_parts[@]+"${_parts[@]}"}; do
                [[ -n "$p" ]] && FORMATS+=("$p")
            done
            shift 2
            ;;
        --arch)
            ARCH="${2:-}"
            shift 2
            ;;
        --version)
            VERSION="${2:-}"
            shift 2
            ;;
        --out-dir)
            OUT_DIR="${2:-}"
            shift 2
            ;;
        --skip-build)
            SKIP_BUILD=1
            shift
            ;;
        --run-tests)
            RUN_TESTS=1
            shift
            ;;
        --offline)
            OFFLINE=1
            shift
            ;;
        --skip-symbols)
            SKIP_SYMBOLS=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "Unknown option: $1" >&2
            usage >&2
            exit 1
            ;;
    esac
done

if [[ ${#FORMATS[@]} -eq 0 ]]; then
    FORMATS=("all")
fi

# Detect host OS
UNAME_S="$(uname -s)"
case "$UNAME_S" in
    Darwin) HOST_OS="macos" ;;
    Linux)  HOST_OS="linux" ;;
    MINGW*|MSYS*|CYGWIN*) HOST_OS="windows" ;;
    *)
        echo "Unsupported host OS: $UNAME_S" >&2
        exit 1
        ;;
esac

if [[ "$TARGET" == "auto" ]]; then
    TARGET="$HOST_OS"
fi

# If running in Git Bash / MSYS2 on Windows, delegate cleanly to scripts/package.ps1
if [[ "$HOST_OS" == "windows" ]]; then
    PS_EXE="$(command -v pwsh || command -v powershell.exe || true)"
    if [[ -z "$PS_EXE" ]]; then
        echo "PowerShell not found to execute scripts/package.ps1" >&2
        exit 1
    fi
    WIN_SCRIPT="$(cygpath -w "$SCRIPT_DIR/package.ps1" 2>/dev/null || echo "$SCRIPT_DIR/package.ps1")"
    PS_ARGS=(-NoProfile -ExecutionPolicy Bypass -File "$WIN_SCRIPT" -Target "$TARGET" -Arch "$ARCH")
    FMT_JOINED="$(IFS=,; echo "${FORMATS[*]}")"
    PS_ARGS+=(-Format "$FMT_JOINED")
    [[ -n "$VERSION" ]] && PS_ARGS+=(-Version "$VERSION")
    [[ -n "$OUT_DIR" ]] && PS_ARGS+=(-OutDir "$OUT_DIR")
    [[ "$SKIP_BUILD" -eq 1 ]] && PS_ARGS+=(-SkipBuild)
    [[ "$RUN_TESTS" -eq 1 ]] && PS_ARGS+=(-RunTests)
    [[ "$OFFLINE" -eq 1 ]] && PS_ARGS+=(-Offline)
    [[ "$SKIP_SYMBOLS" -eq 1 ]] && PS_ARGS+=(-SkipSymbols)
    exec "$PS_EXE" "${PS_ARGS[@]}"
fi

if [[ "$TARGET" == "all" ]]; then
    echo "Note: GPUI requires native OS SDKs (Metal on macOS, Vulkan/Wayland on Linux, D3D11 on Windows)."
    echo "Building packages for host OS ($HOST_OS). For all 3 platforms, run GitHub Actions (.github/workflows/release.yml)."
    TARGET="$HOST_OS"
elif [[ "$TARGET" != "$HOST_OS" ]]; then
    echo "Error: Cannot build '$TARGET' GPUI desktop installers natively on '$HOST_OS'." >&2
    echo "Run this script on a native $TARGET host or trigger '.github/workflows/release.yml'." >&2
    exit 1
fi

read_workspace_version() {
    awk '
        /^\[workspace\.package\]/ { in_ws=1; next }
        /^\[/ && in_ws { in_ws=0 }
        in_ws && /^version[[:space:]]*=/ {
            gsub(/.*=[[:space:]]*"|".*/, "", $0)
            print $0
            exit
        }
    ' "$REPO_ROOT/Cargo.toml"
}

if [[ -z "$VERSION" ]]; then
    VERSION="$(read_workspace_version)"
fi
if [[ -z "$VERSION" ]]; then
    echo "Failed to read workspace version from Cargo.toml" >&2
    exit 1
fi

if [[ "$ARCH" == "auto" ]]; then
    UNAME_M="$(uname -m)"
    case "$UNAME_M" in
        arm64|aarch64) ARCH="aarch64" ;;
        x86_64|amd64)  ARCH="x86_64" ;;
        *)
            echo "Unsupported architecture: $UNAME_M" >&2
            exit 1
            ;;
    esac
fi

if [[ -z "$OUT_DIR" ]]; then
    OUT_DIR="$REPO_ROOT/dist"
fi
mkdir -p "$OUT_DIR"

has_format() {
    local needle="$1"
    for f in "${FORMATS[@]}"; do
        if [[ "$f" == "all" || "$f" == "$needle" ]]; then
            return 0
        fi
    done
    return 1
}

explicit_format() {
    local needle="$1"
    for f in "${FORMATS[@]}"; do
        if [[ "$f" == "$needle" ]]; then
            return 0
        fi
    done
    return 1
}

# NOTE: bash 3.2 (the /bin/bash shipped with macOS) treats an empty array as an
# unbound variable under `set -u`, so arrays that may stay empty are expanded
# with the ${ARR[@]+"${ARR[@]}"} guard instead of plain "${ARR[@]}".
CARGO_FLAGS=()
[[ "$OFFLINE" -eq 1 ]] && CARGO_FLAGS+=(--offline)

cd "$REPO_ROOT"

if [[ "$RUN_TESTS" -eq 1 ]]; then
    echo "==> Running headless unit tests..."
    cargo test ${CARGO_FLAGS[@]+"${CARGO_FLAGS[@]}"} -p zeroview-core -p zeroview-theme -p zeroview-workspace -p zeroview-export
fi

PRODUCED=()

compute_sha256() {
    local sum_file="$1"
    shift
    if command -v sha256sum >/dev/null 2>&1; then
        (cd "$OUT_DIR" && sha256sum "$@") > "$sum_file"
    elif command -v shasum >/dev/null 2>&1; then
        (cd "$OUT_DIR" && shasum -a 256 "$@") > "$sum_file"
    fi
}

# ==============================================================================
# macOS Packaging (.app, .app.zip, .dmg)
# ==============================================================================
package_macos() {
    local stage_dir="$REPO_ROOT/target/packaging-stage/macos-$ARCH"
    rm -rf "$stage_dir"
    mkdir -p "$stage_dir"

    local bin_out="$stage_dir/zeroview"

    # GPUI compiles its Metal shaders at build time with `xcrun metal`. That tool is
    # absent with only the Command Line Tools, and Xcode >= 16 ships it as a separate
    # downloadable component (`xcodebuild -downloadComponent MetalToolchain`), so probe
    # the tool itself rather than its path. Fall back to runtime shader compilation
    # whenever it is unusable.
    if [[ "$SKIP_BUILD" -eq 0 ]] && ! xcrun -sdk macosx metal --version >/dev/null 2>&1; then
        echo "Note: the Metal shader toolchain is unavailable (install it with"
        echo "      'xcodebuild -downloadComponent MetalToolchain'); enabling the"
        echo "      runtime-shaders feature for this build."
        CARGO_FLAGS+=(--features runtime-shaders)
    fi

    if [[ "$SKIP_BUILD" -eq 1 ]]; then
        if [[ "$ARCH" == "universal" ]]; then
            local b_arm="$REPO_ROOT/target/aarch64-apple-darwin/release/zeroview"
            local b_x64="$REPO_ROOT/target/x86_64-apple-darwin/release/zeroview"
            if [[ -f "$b_arm" && -f "$b_x64" ]]; then
                lipo -create "$b_arm" "$b_x64" -output "$bin_out"
            elif [[ -f "$REPO_ROOT/target/release/zeroview" ]]; then
                cp "$REPO_ROOT/target/release/zeroview" "$bin_out"
            else
                echo "Universal binaries not found for --skip-build" >&2
                exit 1
            fi
        else
            local rust_target="${ARCH}-apple-darwin"
            if [[ -f "$REPO_ROOT/target/$rust_target/release/zeroview" ]]; then
                cp "$REPO_ROOT/target/$rust_target/release/zeroview" "$bin_out"
            elif [[ -f "$REPO_ROOT/target/release/zeroview" ]]; then
                cp "$REPO_ROOT/target/release/zeroview" "$bin_out"
            else
                echo "Release binary not found for --skip-build" >&2
                exit 1
            fi
        fi
    else
        if [[ "$ARCH" == "universal" ]]; then
            echo "==> Building ZeroView v$VERSION (macOS universal: aarch64 + x86_64)..."
            rustup target add aarch64-apple-darwin x86_64-apple-darwin >/dev/null 2>&1 || true
            cargo build ${CARGO_FLAGS[@]+"${CARGO_FLAGS[@]}"} --release -p zeroview-app --target aarch64-apple-darwin
            cargo build ${CARGO_FLAGS[@]+"${CARGO_FLAGS[@]}"} --release -p zeroview-app --target x86_64-apple-darwin
            lipo -create \
                "$REPO_ROOT/target/aarch64-apple-darwin/release/zeroview" \
                "$REPO_ROOT/target/x86_64-apple-darwin/release/zeroview" \
                -output "$bin_out"
        else
            local rust_target="${ARCH}-apple-darwin"
            echo "==> Building ZeroView v$VERSION ($rust_target)..."
            cargo build ${CARGO_FLAGS[@]+"${CARGO_FLAGS[@]}"} --release -p zeroview-app --target "$rust_target"
            cp "$REPO_ROOT/target/$rust_target/release/zeroview" "$bin_out"
        fi
    fi

    chmod +x "$bin_out"
    # 保留符号与 DWARF 行号表，供崩溃日志堆栈符号化定位（release 配置 debug = "line-tables-only"）。

    # 归档调试符号到独立的 dist/symbols 目录（不进入安装包、压缩包与 SHA256SUMS）。
    if [[ "$SKIP_SYMBOLS" -eq 0 ]]; then
        local macos_symbols_dir="$OUT_DIR/symbols/macos-$ARCH"
        rm -rf "$macos_symbols_dir"
        mkdir -p "$macos_symbols_dir"
        cp "$bin_out" "$macos_symbols_dir/zeroview"
        if command -v dsymutil >/dev/null 2>&1 && dsymutil "$bin_out" -o "$macos_symbols_dir/ZeroView.dSYM" >/dev/null 2>&1; then
            echo "Archived macOS symbols: $macos_symbols_dir (zeroview + ZeroView.dSYM)"
        else
            echo "Note: dsymutil unavailable or failed; archived unstripped binary at $macos_symbols_dir/zeroview."
        fi
    fi

    # Assemble ZeroView.app bundle
    local app_bundle="$stage_dir/ZeroView.app"
    mkdir -p "$app_bundle/Contents/MacOS" "$app_bundle/Contents/Resources"
    cp "$bin_out" "$app_bundle/Contents/MacOS/zeroview"
    cp "$REPO_ROOT/assets/icons/zeroview.icns" "$app_bundle/Contents/Resources/ZeroView.icns"
    sed "s/@VERSION@/$VERSION/g" "$REPO_ROOT/packaging/macos/Info.plist.in" > "$app_bundle/Contents/Info.plist"
    printf 'APPL????' > "$app_bundle/Contents/PkgInfo"

    local sign_id="${APPLE_SIGNING_IDENTITY:--}"
    echo "==> Code-signing ZeroView.app (identity: $sign_id)..."
    codesign --force --deep --sign "$sign_id" "$app_bundle"

    if has_format "app"; then
        local out_app="$OUT_DIR/ZeroView-$VERSION-macos-$ARCH.app"
        rm -rf "$out_app"
        ditto "$app_bundle" "$out_app"
        echo "Created: $out_app"
    fi

    if has_format "zip" || has_format "app"; then
        local out_zip="$OUT_DIR/ZeroView-$VERSION-macos-$ARCH.app.zip"
        rm -f "$out_zip"
        ditto -c -k --sequesterRsrc --keepParent "$app_bundle" "$out_zip"
        PRODUCED+=("$(basename "$out_zip")")
        echo "Created: $out_zip"
    fi

    if has_format "dmg"; then
        local dmg_src="$stage_dir/dmg-root"
        rm -rf "$dmg_src"
        mkdir -p "$dmg_src"
        ditto "$app_bundle" "$dmg_src/ZeroView.app"
        ln -s /Applications "$dmg_src/Applications"
        cp "$REPO_ROOT/README.md" "$dmg_src/README.md"

        local out_dmg="$OUT_DIR/ZeroView-$VERSION-macos-$ARCH.dmg"
        rm -f "$out_dmg"
        echo "==> Creating macOS DMG: $out_dmg"
        hdiutil create \
            -volname "ZeroView $VERSION" \
            -srcfolder "$dmg_src" \
            -ov \
            -format UDZO \
            "$out_dmg"
        if [[ -n "${APPLE_SIGNING_IDENTITY:-}" ]]; then
            codesign --force --sign "$APPLE_SIGNING_IDENTITY" "$out_dmg"
        fi
        PRODUCED+=("$(basename "$out_dmg")")
        echo "Created: $out_dmg"
    fi

    if [[ ${#PRODUCED[@]} -gt 0 ]]; then
        compute_sha256 "$OUT_DIR/SHA256SUMS-macos-$ARCH.txt" "${PRODUCED[@]}"
    fi
}

# ==============================================================================
# Linux Packaging (.tar.gz, .deb, .AppImage, .rpm)
# ==============================================================================
package_linux() {
    if [[ "$ARCH" == "universal" ]]; then
        ARCH="x86_64"
    fi
    local host_triple
    host_triple="$(rustc -vV | sed -n 's/^host: //p')"
    local rust_target="${ARCH}-unknown-linux-gnu"
    local use_target_flag=1
    if [[ "$host_triple" == "${ARCH}-"* ]]; then
        rust_target="$host_triple"
        use_target_flag=0
    fi

    local stage_dir="$REPO_ROOT/target/packaging-stage/linux-$ARCH"
    rm -rf "$stage_dir"
    mkdir -p "$stage_dir"

    local bin_src
    if [[ "$use_target_flag" -eq 0 ]]; then
        bin_src="$REPO_ROOT/target/release/zeroview"
    else
        bin_src="$REPO_ROOT/target/$rust_target/release/zeroview"
    fi

    if [[ "$SKIP_BUILD" -eq 0 ]]; then
        echo "==> Building ZeroView v$VERSION ($rust_target)..."
        if [[ "$use_target_flag" -eq 0 ]]; then
            cargo build ${CARGO_FLAGS[@]+"${CARGO_FLAGS[@]}"} --release -p zeroview-app
        else
            cargo build ${CARGO_FLAGS[@]+"${CARGO_FLAGS[@]}"} --release -p zeroview-app --target "$rust_target"
        fi
    elif [[ ! -f "$bin_src" && -f "$REPO_ROOT/target/release/zeroview" ]]; then
        bin_src="$REPO_ROOT/target/release/zeroview"
    elif [[ ! -f "$bin_src" && -f "$REPO_ROOT/target/$rust_target/release/zeroview" ]]; then
        bin_src="$REPO_ROOT/target/$rust_target/release/zeroview"
    fi

    if [[ ! -f "$bin_src" ]]; then
        echo "Release binary not found at $bin_src" >&2
        exit 1
    fi

    local bin_staged="$stage_dir/zeroview"
    cp "$bin_src" "$bin_staged"
    chmod 0755 "$bin_staged"
    # 保留符号与调试行表，避免发布版崩溃堆栈退化为裸地址。

    # 归档调试符号到独立的 dist/symbols 目录（不进入安装包、压缩包与 SHA256SUMS）。
    if [[ "$SKIP_SYMBOLS" -eq 0 ]]; then
        local linux_symbols_dir="$OUT_DIR/symbols/linux-$ARCH"
        rm -rf "$linux_symbols_dir"
        mkdir -p "$linux_symbols_dir"
        cp "$bin_src" "$linux_symbols_dir/zeroview"
        if command -v objcopy >/dev/null 2>&1 && objcopy --only-keep-debug "$bin_src" "$linux_symbols_dir/zeroview.debug" >/dev/null 2>&1; then
            echo "Archived Linux symbols: $linux_symbols_dir (zeroview + zeroview.debug)"
        else
            echo "Note: objcopy unavailable or failed; archived unstripped binary at $linux_symbols_dir/zeroview."
        fi
    fi

    # 1. Portable .tar.gz with desktop/mime/icons & install.sh
    if has_format "tar.gz"; then
        local pkg_name="ZeroView-$VERSION-linux-$ARCH"
        local tar_root="$stage_dir/$pkg_name"
        mkdir -p \
            "$tar_root/bin" \
            "$tar_root/share/applications" \
            "$tar_root/share/mime/packages" \
            "$tar_root/share/icons/hicolor/scalable/apps"

        cp "$bin_staged" "$tar_root/bin/zeroview"
        cp "$REPO_ROOT/packaging/linux/zeroview.desktop" "$tar_root/share/applications/zeroview.desktop"
        cp "$REPO_ROOT/packaging/linux/zeroview.xml" "$tar_root/share/mime/packages/zeroview.xml"
        cp "$REPO_ROOT/assets/icons/zeroview.svg" "$tar_root/share/icons/hicolor/scalable/apps/zeroview.svg"
        for sz in 16 24 32 48 64 128 256 512; do
            mkdir -p "$tar_root/share/icons/hicolor/${sz}x${sz}/apps"
            cp "$REPO_ROOT/assets/icons/png/${sz}x${sz}.png" \
               "$tar_root/share/icons/hicolor/${sz}x${sz}/apps/zeroview.png"
        done
        cp "$REPO_ROOT/packaging/linux/install.sh" "$tar_root/install.sh"
        cp "$REPO_ROOT/packaging/linux/uninstall.sh" "$tar_root/uninstall.sh"
        chmod 0755 "$tar_root/install.sh" "$tar_root/uninstall.sh"
        cp "$REPO_ROOT/README.md" "$tar_root/README.md"
        cp "$REPO_ROOT/ARCHITECTURE.md" "$tar_root/ARCHITECTURE.md"

        local out_tar="$OUT_DIR/${pkg_name}.tar.gz"
        tar -C "$stage_dir" -czf "$out_tar" "$pkg_name"
        PRODUCED+=("$(basename "$out_tar")")
        echo "Created: $out_tar"
    fi

    # 2. Debian .deb package
    if has_format "deb"; then
        if command -v dpkg-deb >/dev/null 2>&1; then
            local deb_arch
            case "$ARCH" in
                x86_64)  deb_arch="amd64" ;;
                aarch64) deb_arch="arm64" ;;
                *)       deb_arch="$ARCH" ;;
            esac
            local deb_root="$stage_dir/deb-root"
            mkdir -p \
                "$deb_root/DEBIAN" \
                "$deb_root/usr/bin" \
                "$deb_root/usr/share/applications" \
                "$deb_root/usr/share/mime/packages" \
                "$deb_root/usr/share/icons/hicolor/scalable/apps" \
                "$deb_root/usr/share/doc/zeroview"

            cp "$bin_staged" "$deb_root/usr/bin/zeroview"
            chmod 0755 "$deb_root/usr/bin/zeroview"
            cp "$REPO_ROOT/packaging/linux/zeroview.desktop" "$deb_root/usr/share/applications/zeroview.desktop"
            cp "$REPO_ROOT/packaging/linux/zeroview.xml" "$deb_root/usr/share/mime/packages/zeroview.xml"
            cp "$REPO_ROOT/assets/icons/zeroview.svg" "$deb_root/usr/share/icons/hicolor/scalable/apps/zeroview.svg"
            cp "$REPO_ROOT/README.md" "$deb_root/usr/share/doc/zeroview/README.md"
            for sz in 16 24 32 48 64 128 256 512; do
                mkdir -p "$deb_root/usr/share/icons/hicolor/${sz}x${sz}/apps"
                cp "$REPO_ROOT/assets/icons/png/${sz}x${sz}.png" \
                   "$deb_root/usr/share/icons/hicolor/${sz}x${sz}/apps/zeroview.png"
            done

            local installed_kb
            installed_kb="$(du -sk "$deb_root/usr" | awk '{print $1}')"
            cat > "$deb_root/DEBIAN/control" <<EOF
Package: zeroview
Version: $VERSION
Section: editors
Priority: optional
Architecture: $deb_arch
Installed-Size: $installed_kb
Depends: libc6, libfontconfig1, libfreetype6, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libxcb1, libxcb-render0, libxcb-shape0, libxcb-xfixes0, libvulkan1
Recommends: pandoc, xdg-utils
Maintainer: ZeroView Contributors <noreply@zeroview.io>
Homepage: https://github.com/zeroview/ZeroView
Description: Lightweight pure-Rust Markdown editor and reader
 ZeroView is a Typora-inspired Markdown editor and reader built on pure Rust
 and GPUI with Instant Rendering, Source Mode, Focus/Typewriter modes, GFM
 tables, math rendering, and HTML/PDF/Pandoc export.
EOF
            cat > "$deb_root/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database /usr/share/applications || true
command -v update-mime-database >/dev/null 2>&1 && update-mime-database /usr/share/mime || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -f -t /usr/share/icons/hicolor >/dev/null 2>&1 || true
EOF
            cat > "$deb_root/DEBIAN/postrm" <<'EOF'
#!/bin/sh
set -e
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database /usr/share/applications || true
command -v update-mime-database >/dev/null 2>&1 && update-mime-database /usr/share/mime || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -f -t /usr/share/icons/hicolor >/dev/null 2>&1 || true
EOF
            chmod 0755 "$deb_root/DEBIAN/postinst" "$deb_root/DEBIAN/postrm"

            local out_deb="$OUT_DIR/zeroview_${VERSION}_${deb_arch}.deb"
            dpkg-deb --build --root-owner-group "$deb_root" "$out_deb"
            PRODUCED+=("$(basename "$out_deb")")
            echo "Created: $out_deb"
        elif explicit_format "deb"; then
            echo "Error: dpkg-deb not found; cannot build .deb package." >&2
            exit 1
        else
            echo "dpkg-deb not found — skipped optional .deb package."
        fi
    fi

    # 3. AppImage
    if has_format "appimage"; then
        local appimage_tool="${APPIMAGETOOL:-$(command -v appimagetool || command -v appimagetool-x86_64.AppImage || true)}"
        if [[ -n "$appimage_tool" ]]; then
            local appdir="$stage_dir/ZeroView.AppDir"
            mkdir -p \
                "$appdir/usr/bin" \
                "$appdir/usr/share/applications" \
                "$appdir/usr/share/metainfo" \
                "$appdir/usr/share/icons/hicolor/256x256/apps" \
                "$appdir/usr/share/icons/hicolor/scalable/apps"

            cp "$bin_staged" "$appdir/usr/bin/zeroview"
            chmod 0755 "$appdir/usr/bin/zeroview"
            cp "$REPO_ROOT/packaging/linux/zeroview.desktop" "$appdir/zeroview.desktop"
            cp "$REPO_ROOT/packaging/linux/zeroview.desktop" "$appdir/usr/share/applications/zeroview.desktop"
            cp "$REPO_ROOT/assets/icons/png/256x256.png" "$appdir/zeroview.png"
            cp "$REPO_ROOT/assets/icons/png/256x256.png" "$appdir/.DirIcon"
            cp "$REPO_ROOT/assets/icons/png/256x256.png" "$appdir/usr/share/icons/hicolor/256x256/apps/zeroview.png"
            cp "$REPO_ROOT/assets/icons/zeroview.svg" "$appdir/usr/share/icons/hicolor/scalable/apps/zeroview.svg"

            cat > "$appdir/AppRun" <<'EOF'
#!/bin/sh
HERE="$(dirname "$(readlink -f "${0}")")"
exec "${HERE}/usr/bin/zeroview" "$@"
EOF
            chmod 0755 "$appdir/AppRun"

            local out_appimage="$OUT_DIR/ZeroView-$VERSION-linux-$ARCH.AppImage"
            rm -f "$out_appimage"
            ARCH="$ARCH" APPIMAGE_EXTRACT_AND_RUN=1 "$appimage_tool" "$appdir" "$out_appimage"
            chmod +x "$out_appimage"
            PRODUCED+=("$(basename "$out_appimage")")
            echo "Created: $out_appimage"
        elif explicit_format "appimage"; then
            echo "Error: appimagetool not found (set APPIMAGETOOL or install appimagetool)." >&2
            exit 1
        else
            echo "appimagetool not found — skipped optional .AppImage package."
        fi
    fi

    # 4. RPM (when rpmbuild is installed or --format rpm requested)
    if explicit_format "rpm" || (has_format "rpm" && command -v rpmbuild >/dev/null 2>&1); then
        if command -v rpmbuild >/dev/null 2>&1; then
            local rpm_top="$stage_dir/rpmbuild"
            mkdir -p "$rpm_top"/{BUILD,RPMS,SOURCES,SPECS,SRPMS}
            local spec_file="$rpm_top/SPECS/zeroview.spec"
            # RPM Version 字段禁止包含 '-'，预发布号（如 0.2.0-rc.1）需拆入 Release 字段
            local rpm_version="$VERSION"
            local rpm_release='1%{?dist}'
            if [[ "$VERSION" == *-* ]]; then
                rpm_version="${VERSION%%-*}"
                local rpm_pre="${VERSION#*-}"
                rpm_pre="${rpm_pre//-/.}"
                rpm_release="0.${rpm_pre}%{?dist}"
            fi
            cat > "$spec_file" <<EOF
Name:           zeroview
Version:        $rpm_version
Release:        $rpm_release
Summary:        Lightweight pure-Rust Markdown editor and reader
License:        LicenseRef-MITNC-1.0
URL:            https://github.com/zeroview/ZeroView
Requires:       fontconfig freetype libxkbcommon libxkbcommon-x11 wayland-libs-client libxcb vulkan-loader

%description
ZeroView is a Typora-inspired Markdown editor and reader built on pure Rust and GPUI.

%install
mkdir -p %{buildroot}/usr/bin
mkdir -p %{buildroot}/usr/share/applications
mkdir -p %{buildroot}/usr/share/mime/packages
mkdir -p %{buildroot}/usr/share/icons/hicolor/scalable/apps
install -m 0755 "$bin_staged" %{buildroot}/usr/bin/zeroview
install -m 0644 "$REPO_ROOT/packaging/linux/zeroview.desktop" %{buildroot}/usr/share/applications/zeroview.desktop
install -m 0644 "$REPO_ROOT/packaging/linux/zeroview.xml" %{buildroot}/usr/share/mime/packages/zeroview.xml
install -m 0644 "$REPO_ROOT/assets/icons/zeroview.svg" %{buildroot}/usr/share/icons/hicolor/scalable/apps/zeroview.svg
for sz in 16 24 32 48 64 128 256 512; do
    mkdir -p %{buildroot}/usr/share/icons/hicolor/\${sz}x\${sz}/apps
    install -m 0644 "$REPO_ROOT/assets/icons/png/\${sz}x\${sz}.png" %{buildroot}/usr/share/icons/hicolor/\${sz}x\${sz}/apps/zeroview.png
done

%files
/usr/bin/zeroview
/usr/share/applications/zeroview.desktop
/usr/share/mime/packages/zeroview.xml
/usr/share/icons/hicolor/*/apps/zeroview.*
EOF
            rpmbuild --define "_topdir $rpm_top" -bb "$spec_file"
            local built_rpm
            built_rpm="$(find "$rpm_top/RPMS" -name '*.rpm' | head -n 1)"
            if [[ -n "$built_rpm" ]]; then
                local out_rpm="$OUT_DIR/$(basename "$built_rpm")"
                cp "$built_rpm" "$out_rpm"
                PRODUCED+=("$(basename "$out_rpm")")
                echo "Created: $out_rpm"
            fi
        else
            echo "Error: rpmbuild not found; cannot build .rpm package." >&2
            exit 1
        fi
    fi

    if [[ ${#PRODUCED[@]} -gt 0 ]]; then
        compute_sha256 "$OUT_DIR/SHA256SUMS-linux-$ARCH.txt" "${PRODUCED[@]}"
    fi
}

case "$TARGET" in
    macos) package_macos ;;
    linux) package_linux ;;
    *)
        echo "Unsupported target: $TARGET" >&2
        exit 1
        ;;
esac

echo ""
echo "Packaged $TARGET artifacts in $OUT_DIR:"
for item in ${PRODUCED[@]+"${PRODUCED[@]}"}; do
    echo "  - $OUT_DIR/$item"
done
