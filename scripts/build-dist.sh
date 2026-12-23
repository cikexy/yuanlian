#!/usr/bin/env bash
# One-shot local release builder for YuanLian.
#
# Produces (version taken from client/Cargo.toml):
#   dist/yuanlian-universal                          macOS universal (arm64 + x86_64)
#   dist/YuanLian.app                                drag-install app bundle
#   dist/yuanlian-macos-universal.zip                zipped app bundle
#   dist/YuanLian-<ver>-macos-universal.dmg          drag-to-Applications disk image
#   dist/YuanLian-<ver>-macos-universal.pkg          Installer package (/Applications)
#   dist/yuanlian-windows-x64.zip                    portable Windows exe
#   dist/YuanLian-Setup-<ver>-x64.exe                Windows NSIS installer (if makensis)
#
# Requirements (on macOS): rustup targets aarch64-apple-darwin, x86_64-apple-darwin
# and x86_64-pc-windows-gnu + mingw-w64; `brew install makensis` for the Windows
# installer; Xcode command line tools for lipo/ditto/hdiutil/pkgbuild.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="$(grep -m1 '^version' "$ROOT/client/Cargo.toml" | sed -E 's/.*"([^"]+)".*/\1/')"
WIN_EXE="$ROOT/client/target/x86_64-pc-windows-gnu/release/yuanlian.exe"
DIST="$ROOT/dist"
mkdir -p "$DIST"

echo "==> Building YuanLian $VERSION (macOS arm64, macOS x86_64, Windows x86_64)"
if [ ! -f "$ROOT/client/assets/AppIcon.icns" ] || [ ! -f "$ROOT/client/assets/AppIcon.ico" ]; then
  bash "$ROOT/scripts/make-icons.sh"
fi
(
  cd "$ROOT/client"
  cargo build --release --target aarch64-apple-darwin
  cargo build --release --target x86_64-apple-darwin
  cargo build --release --target x86_64-pc-windows-gnu
)

echo "==> Packaging macOS app, zip, DMG and PKG"
lipo -create \
  "$ROOT/client/target/aarch64-apple-darwin/release/yuanlian" \
  "$ROOT/client/target/x86_64-apple-darwin/release/yuanlian" \
  -output "$DIST/yuanlian-universal"
bash "$ROOT/scripts/make-macos-app.sh" "$DIST/yuanlian-universal" "$DIST/YuanLian.app"
rm -f "$DIST/yuanlian-macos-universal.zip"
ditto -c -k --norsrc --keepParent "$DIST/YuanLian.app" "$DIST/yuanlian-macos-universal.zip"
bash "$ROOT/scripts/make-macos-dmg.sh" "$DIST/YuanLian.app" "$DIST/YuanLian-${VERSION}-macos-universal.dmg"
bash "$ROOT/scripts/make-macos-pkg.sh" "$DIST/YuanLian.app" "$DIST/YuanLian-${VERSION}-macos-universal.pkg"

echo "==> Packaging Windows portable zip and installer"
rm -rf "$DIST/yuanlian-windows-x64"
mkdir -p "$DIST/yuanlian-windows-x64"
cp "$WIN_EXE" "$DIST/yuanlian-windows-x64/yuanlian.exe"
cp "$ROOT/packaging/README.txt" "$DIST/yuanlian-windows-x64/README.txt"
rm -f "$DIST/yuanlian-windows-x64.zip"
(cd "$DIST" && zip -qr yuanlian-windows-x64.zip yuanlian-windows-x64)

if command -v makensis >/dev/null 2>&1; then
  rm -f "$DIST/YuanLian-Setup-${VERSION}-x64.exe"
  makensis -V2 \
    -DVERSION="$VERSION" \
    -DSOURCE_EXE="$DIST/yuanlian-windows-x64/yuanlian.exe" \
    -DICON_PATH="$ROOT/client/assets/AppIcon.ico" \
    -DREADME_PATH="$ROOT/packaging/README.txt" \
    -DOUT_FILE="$DIST/YuanLian-Setup-${VERSION}-x64.exe" \
    "$ROOT/scripts/windows-installer.nsi"
  echo "    $DIST/YuanLian-Setup-${VERSION}-x64.exe"
else
  echo "warning: makensis not found; skipped Windows installer (install with: brew install makensis)" >&2
fi

cp "$ROOT/packaging/README.txt" "$DIST/README.txt"
echo "==> Done. Artifacts in $DIST:"
ls -lh "$DIST" | sed 's/^/    /'
