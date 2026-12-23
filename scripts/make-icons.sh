#!/usr/bin/env bash
# Generates the app icon assets from scripts/make-icon.swift:
#   client/assets/icon-1024.png, AppIcon.icns (macOS) and AppIcon.ico (Windows).
# Requires macOS (swift, sips, iconutil). Safe to re-run.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ASSETS="$ROOT/client/assets"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
mkdir -p "$ASSETS"

swift "$ROOT/scripts/make-icon.swift" "$TMP/icon-1024.png"
cp "$TMP/icon-1024.png" "$ASSETS/icon-1024.png"

# --- macOS .icns -----------------------------------------------------------------
ICONSET="$TMP/AppIcon.iconset"
mkdir -p "$ICONSET"
for pair in "16 16x16" "32 16x16@2x" "32 32x32" "64 32x32@2x" "128 128x128" "256 128x128@2x" "256 256x256" "512 256x256@2x" "512 512x512" "1024 512x512@2x"; do
  px="${pair%% *}"
  name="${pair#* }"
  sips -z "$px" "$px" "$TMP/icon-1024.png" --out "$ICONSET/icon_${name}.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$ASSETS/AppIcon.icns"

# --- Windows .ico (PNG-compressed entries, Vista+) --------------------------------
for px in 16 24 32 48 64 128 256; do
  sips -z "$px" "$px" "$TMP/icon-1024.png" --out "$TMP/icon-${px}.png" >/dev/null
done
python3 - "$TMP" "$ASSETS/AppIcon.ico" <<'PY'
import struct, sys
from pathlib import Path
tmp, out = Path(sys.argv[1]), Path(sys.argv[2])
sizes = [16, 24, 32, 48, 64, 128, 256]
images = [(s, (tmp / f"icon-{s}.png").read_bytes()) for s in sizes]
header = struct.pack("<HHH", 0, 1, len(images))
offset = 6 + 16 * len(images)
entries, blob = b"", b""
for size, data in images:
    w = 0 if size >= 256 else size
    entries += struct.pack("<BBBBHHII", w, w, 0, 0, 1, 32, len(data), offset)
    blob += data
    offset += len(data)
out.write_bytes(header + entries + blob)
print(f"wrote {out} ({len(images)} sizes)")
PY

echo "Icons written: $ASSETS/AppIcon.icns, $ASSETS/AppIcon.ico, $ASSETS/icon-1024.png"
