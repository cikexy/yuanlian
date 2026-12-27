#!/usr/bin/env bash
# Run from the extracted source folder: bash scripts/build-mac-local.sh
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ "$(uname -s)" != Darwin ]]; then
  echo "请在 Mac 上运行此脚本。"
  exit 1
fi
if ! command -v cargo >/dev/null; then
  echo "请先安装 Rust 稳定版和 Xcode 命令行工具。"
  exit 1
fi
cargo build --locked --release --manifest-path client/Cargo.toml
mkdir -p dist
output="$(mktemp -d "$PWD/dist/local.XXXXXXXX")"
bash scripts/make-macos-app.sh client/target/release/yuanlian "$output/远联.app"
if [[ ! -x /opt/homebrew/bin/ffmpeg && ! -x /usr/local/bin/ffmpeg && ! -x "${YUANLIAN_FFMPEG:-}" ]]; then
  echo "未找到 FFmpeg，局域网将使用 JPEG。要启用 H.264，请安装含 VideoToolbox 的 FFmpeg 后重启远联。"
fi
echo "应用已生成在 $output/远联.app"
