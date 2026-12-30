#!/usr/bin/env bash
# Builds 远联.app from a compiled unified client binary.
# Usage: make-macos-app.sh <binary> <output-app-dir>
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BINARY="${1:?usage: make-macos-app.sh <binary> <output-app-dir>}"
APP="${2:?usage: make-macos-app.sh <binary> <output-app-dir>}"
VERSION="${YUANLIAN_VERSION:-$(grep -m1 '^version' "$ROOT/client/Cargo.toml" | sed -E 's/.*"([^"]+)".*/\1/')}"

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BINARY" "$APP/Contents/MacOS/yuanlian"
chmod +x "$APP/Contents/MacOS/yuanlian"

if [ -f "$ROOT/client/assets/AppIcon.icns" ]; then
  cp "$ROOT/client/assets/AppIcon.icns" "$APP/Contents/Resources/AppIcon.icns"
  ICON_KEY='<key>CFBundleIconFile</key>
  <string>AppIcon</string>'
else
  ICON_KEY=''
fi

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>zh_CN</string>
  <key>CFBundleDisplayName</key>
  <string>远联</string>
  <key>CFBundleName</key>
  <string>远联</string>
  <key>CFBundleExecutable</key>
  <string>yuanlian</string>
  <key>CFBundleIdentifier</key>
  <string>io.yuanlian.desktop</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundleVersion</key>
  <string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key>
  <string>11.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSMicrophoneUsageDescription</key>
  <string>仅在你为本次远程协助勾选共享麦克风并同意连接后，向直连的对方发送语音。</string>
  <key>NSAudioCaptureUsageDescription</key>
  <string>远联需要录制系统音频，以便把本机正在播放的声音共享给远程控制端。</string>
  <key>NSScreenCaptureUsageDescription</key>
  <string>远联需要录制屏幕画面，以便向远程控制端共享本机屏幕。</string>
  <key>NSLocalNetworkUsageDescription</key>
  <string>远联在局域网配对页发现附近设备，并在连接验证通过后尝试直传画面。</string>
  ${ICON_KEY}
</dict>
</plist>
PLIST

# Ad-hoc signature so macOS can launch the locally built bundle. This is not
# Developer ID signing or notarization; downloadable builds may require the
# user to approve the app in System Settings -> Privacy & Security once.
if command -v codesign >/dev/null 2>&1; then
  codesign --force --deep --sign - "$APP" >/dev/null
fi
echo "Built macOS app: $APP (version $VERSION)"
