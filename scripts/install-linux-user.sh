#!/usr/bin/env bash
# Installs (or upgrades in-place) OpenOutlookRust into standard XDG user directories:
#   Binary:   ~/.local/bin/openoutlook-desktop
#   Icons:    ~/.local/share/icons/hicolor/{32x32,128x128,256x256}/apps/openoutlook-desktop.png
#   Shortcut: ~/.local/share/applications/openoutlook-rust.desktop
#   Config:   ~/.config/OpenOutlook/openoutlook-rust-*.json   (0700 dir, 0600 files)
#   Mirrors:  ~/.local/share/OpenOutlook/rust-mirrors/        (0700 dir)
#   State:    ~/.local/state/OpenOutlook/                     (0700 dir)
#
# Never requires sudo and safely replaces an existing installation atomically.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

DEB_PATH="${1:-}"
if [[ -z "$DEB_PATH" ]]; then
  DEB_PATH="$(ls -t "${REPO_ROOT}"/dist/openoutlook-rust_*_amd64.deb 2>/dev/null | head -n 1 || true)"
fi
if [[ -z "$DEB_PATH" || ! -f "$DEB_PATH" ]]; then
  echo "No openoutlook-rust .deb found in ${REPO_ROOT}/dist/. Run scripts/build-linux-docker.sh all first." >&2
  exit 1
fi

BIN_DIR="${HOME}/.local/bin"
APP_DIR="${HOME}/.local/share/applications"
ICON_BASE="${HOME}/.local/share/icons/hicolor"
CFG_DIR="${XDG_CONFIG_HOME:-${HOME}/.config}/OpenOutlook"
DATA_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}/OpenOutlook/rust-mirrors"
STATE_DIR="${XDG_STATE_HOME:-${HOME}/.local/state}/OpenOutlook"

mkdir -p "$BIN_DIR" "$APP_DIR" \
  "${ICON_BASE}/32x32/apps" \
  "${ICON_BASE}/128x128/apps" \
  "${ICON_BASE}/256x256/apps" \
  "${ICON_BASE}/512x512/apps"
mkdir -p -m 700 "$CFG_DIR" "$DATA_DIR" "$STATE_DIR"

STAGE="$(mktemp -d /tmp/openoutlook-rust-install.XXXXXX)"
trap 'rm -rf "$STAGE"' EXIT

dpkg-deb -x "$DEB_PATH" "$STAGE"

# Atomic binary install (works cleanly even if an older instance is currently running)
install -m 0755 "${STAGE}/usr/bin/openoutlook-desktop" "${BIN_DIR}/openoutlook-desktop.new"
mv -f "${BIN_DIR}/openoutlook-desktop.new" "${BIN_DIR}/openoutlook-desktop"

# Icons (install under both openoutlook-desktop.png and openoutlook-rust.png)
for sz in 32x32 128x128 256x256 512x512; do
  src_icon="${STAGE}/usr/share/icons/hicolor/${sz}/apps/openoutlook-desktop.png"
  if [[ -f "$src_icon" ]]; then
    install -m 0644 "$src_icon" "${ICON_BASE}/${sz}/apps/openoutlook-desktop.png"
    install -m 0644 "$src_icon" "${ICON_BASE}/${sz}/apps/openoutlook-rust.png"
  fi
done

# Desktop entry for the Apps menu (unlink first so GNOME Shell evicts any cached icon actor)
rm -f "${APP_DIR}/openoutlook-rust.desktop"
sleep 0.3
cat > "${APP_DIR}/openoutlook-rust.desktop.tmp" <<EOF
[Desktop Entry]
Type=Application
Name=OpenOutlook Rust
GenericName=Email Client
Comment=Classic Outlook desktop email client (Rust + openpst)
Exec=${BIN_DIR}/openoutlook-desktop %u
Icon=openoutlook-rust
Terminal=false
Categories=Network;Email;Office;
Keywords=email;mail;outlook;pst;gmail;hotmail;
StartupNotify=true
StartupWMClass=openoutlook-desktop
EOF
chmod 0644 "${APP_DIR}/openoutlook-rust.desktop.tmp"
mv -f "${APP_DIR}/openoutlook-rust.desktop.tmp" "${APP_DIR}/openoutlook-rust.desktop"

# Ensure hicolor index.theme exists for gtk-update-icon-cache, then refresh caches
if [[ ! -f "${ICON_BASE}/index.theme" && -f /usr/share/icons/hicolor/index.theme ]]; then
  cp /usr/share/icons/hicolor/index.theme "${ICON_BASE}/index.theme"
fi
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -f -t "$ICON_BASE" >/dev/null 2>&1 || true
fi

# Clean up old /tmp/oo-run scratch extract if present
if [[ -d /tmp/oo-run ]]; then
  rm -rf /tmp/oo-run || true
fi

PKG_VER="$(dpkg-deb -f "$DEB_PATH" Version 2>/dev/null || echo unknown)"
echo "Installed OpenOutlook Rust v${PKG_VER}:"
echo "  Binary:   ${BIN_DIR}/openoutlook-desktop"
echo "  Shortcut: ${APP_DIR}/openoutlook-rust.desktop"
echo "  Config:   ${CFG_DIR}/openoutlook-rust-*.json"
echo "  Mirrors:  ${DATA_DIR}/"
echo "  State:    ${STATE_DIR}/"
