#!/usr/bin/env bash
# Builds a drag-to-install macOS disk image from a built YuanLian.app:
# the mounted volume contains YuanLian.app plus an "Applications" shortcut so
# the user can drag the app into /Applications.
#
# Usage: make-macos-dmg.sh [path/to/YuanLian.app] [output.dmg]
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP="${1:-$ROOT/dist/YuanLian.app}"
VERSION="${YUANLIAN_VERSION:-$(grep -m1 '^version' "$ROOT/client/Cargo.toml" | sed -E 's/.*"([^"]+)".*/\1/')}"
OUT="${2:-$ROOT/dist/YuanLian-${VERSION}-macos-universal.dmg}"

if [ ! -d "$APP/Contents/MacOS" ] || [ ! -f "$APP/Contents/MacOS/yuanlian" ]; then
  echo "error: $APP is not a built YuanLian.app (run scripts/make-macos-app.sh first)" >&2
  exit 1
fi

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
mkdir -p "$STAGE/volume"
# ditto preserves extended attributes, permissions and the ad-hoc signature.
ditto "$APP" "$STAGE/volume/YuanLian.app"
ln -s /Applications "$STAGE/volume/Applications"
mkdir -p "$(dirname "$OUT")"
rm -f "$OUT"

hdiutil create \
  -volname "远联 YuanLian" \
  -srcfolder "$STAGE/volume" \
  -ov -format UDZO -fs HFS+ \
  "$OUT" >/dev/null

echo "Built macOS DMG: $OUT"
hdiutil imageinfo "$OUT" | grep -E "Format Description|Checksum Type" | head -2 || true
