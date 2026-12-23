#!/usr/bin/env bash
# Builds a standard macOS Installer package (.pkg) that installs YuanLian.app
# into /Applications. The DMG made by make-macos-dmg.sh is the drag-install
# alternative; this package suits managed / scripted installs.
#
# Usage: make-macos-pkg.sh [path/to/YuanLian.app] [output.pkg]
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP="${1:-$ROOT/dist/YuanLian.app}"
VERSION="${YUANLIAN_VERSION:-$(grep -m1 '^version' "$ROOT/client/Cargo.toml" | sed -E 's/.*"([^"]+)".*/\1/')}"
OUT="${2:-$ROOT/dist/YuanLian-${VERSION}-macos-universal.pkg}"

if [ ! -d "$APP/Contents/MacOS" ] || [ ! -f "$APP/Contents/MacOS/yuanlian" ]; then
  echo "error: $APP is not a built YuanLian.app (run scripts/make-macos-app.sh first)" >&2
  exit 1
fi

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
mkdir -p "$STAGE/root/Applications"
ditto "$APP" "$STAGE/root/Applications/YuanLian.app"
mkdir -p "$(dirname "$OUT")"
rm -f "$OUT"

# Component package (installs the app), then a product archive for distribution.
pkgbuild \
  --root "$STAGE/root" \
  --install-location "/" \
  --identifier "io.yuanlian.desktop" \
  --version "$VERSION" \
  --ownership recommended \
  "$STAGE/YuanLian-component.pkg" >/dev/null
productbuild \
  --package "$STAGE/YuanLian-component.pkg" \
  --identifier "io.yuanlian.desktop.pkg" \
  --version "$VERSION" \
  "$OUT" >/dev/null

echo "Built macOS PKG: $OUT"
