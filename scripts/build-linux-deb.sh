#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
BUILD_DIR="${OO_BUILD_DIR:-/tmp/oo-linux-build}"

cd "$BUILD_DIR"
BIN="target/release/openoutlook-desktop"

echo "=== Direct DT_NEEDED ==="
readelf -d "$BIN" | grep NEEDED

echo "=== PST engine check ==="
if ldd "$BIN" | grep -iq openpst; then
  echo "ERROR: a libopenpst shared library is linked (the app uses the pure-Rust openpst-rs engine)!"
  exit 1
fi
echo "PASS: no libopenpst shared library (pure-Rust openpst-rs engine)"

echo "=== Zero OpenSSL runtime dependency check ==="
if ldd "$BIN" | grep -iqE 'libssl|libcrypto'; then
  echo "ERROR: OpenSSL (libssl/libcrypto) is dynamically linked!"
  exit 1
fi
echo "PASS: zero libssl/libcrypto runtime dependency (pure-Rust rustls + oo7 native_crypto)"

APP_VERSION="$(grep -m1 '^version = ' Cargo.toml | tr -d '\r' | sed -E 's/version = "([^"]+)"/\1/')"
APP_VERSION="${APP_VERSION:-0.1.1}"
PKG_NAME="openoutlook-rust"
PKG_DIR="/tmp/oo-deb-stage/${PKG_NAME}_${APP_VERSION}_amd64"
rm -rf /tmp/oo-deb-stage
mkdir -p \
  "$PKG_DIR/DEBIAN" \
  "$PKG_DIR/usr/bin" \
  "$PKG_DIR/usr/share/applications" \
  "$PKG_DIR/usr/share/icons/hicolor/32x32/apps" \
  "$PKG_DIR/usr/share/icons/hicolor/128x128/apps" \
  "$PKG_DIR/usr/share/icons/hicolor/256x256/apps" \
  "$PKG_DIR/usr/share/icons/hicolor/512x512/apps"

cp "$BIN" "$PKG_DIR/usr/bin/openoutlook-desktop"
strip "$PKG_DIR/usr/bin/openoutlook-desktop" || true
chmod 0755 "$PKG_DIR/usr/bin/openoutlook-desktop"

cp apps/desktop/src-tauri/icons/32x32.png      "$PKG_DIR/usr/share/icons/hicolor/32x32/apps/openoutlook-desktop.png"
cp apps/desktop/src-tauri/icons/128x128.png    "$PKG_DIR/usr/share/icons/hicolor/128x128/apps/openoutlook-desktop.png"
cp apps/desktop/src-tauri/icons/128x128@2x.png "$PKG_DIR/usr/share/icons/hicolor/256x256/apps/openoutlook-desktop.png"
cp apps/desktop/src-tauri/icons/icon.png       "$PKG_DIR/usr/share/icons/hicolor/512x512/apps/openoutlook-desktop.png"

cat > "$PKG_DIR/usr/share/applications/openoutlook-rust.desktop" <<'EOF'
[Desktop Entry]
Name=OpenOutlook
Comment=OpenOutlook — Rust desktop mail client (pure-Rust openpst-rs PST engine)
Exec=/usr/bin/openoutlook-desktop
Icon=openoutlook-desktop
Terminal=false
Type=Application
Categories=Network;Email;
StartupWMClass=openoutlook-desktop
EOF

INSTALLED_SIZE=$(du -sk "$PKG_DIR/usr" | awk '{print $1}')

cat > "$PKG_DIR/DEBIAN/control" <<EOF
Package: ${PKG_NAME}
Version: ${APP_VERSION}
Section: mail
Priority: optional
Architecture: amd64
Installed-Size: ${INSTALLED_SIZE}
Maintainer: OpenOutlook Contributors <dev@openoutlook.local>
Depends: libwebkit2gtk-4.1-0, libgtk-3-0t64 | libgtk-3-0, libcairo2, libgdk-pixbuf-2.0-0, libglib2.0-0t64 | libglib2.0-0, libpango-1.0-0, libsoup-3.0-0, libjavascriptcoregtk-4.1-0, libdbus-1-3
Recommends: libayatana-appindicator3-1 | libappindicator3-1
Description: OpenOutlookRust Tauri v2 + openpst-rs desktop client
 Rust (pure-Rust openpst-rs PST engine) + Tauri v2 desktop mail client
 with sandboxed WebKitGTK HTML reading pane, custom oo-img URI scheme,
 multi-window WYSIWYG compose, and OS Secret Service integration.
EOF

dpkg-deb --root-owner-group --build "$PKG_DIR"
mkdir -p "${REPO_ROOT}/dist"
OUT_DEB="${REPO_ROOT}/dist/${PKG_NAME}_${APP_VERSION}_amd64.deb"
cp "${PKG_DIR}.deb" "$OUT_DEB"
chmod 0664 "$OUT_DEB" || true

echo "=== DEB INFO ==="
dpkg-deb --info "$OUT_DEB"
ls -lh "$OUT_DEB"
