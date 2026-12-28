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
echo "原生 H.264 使用 ScreenCaptureKit 和 VideoToolbox，无需单独安装 FFmpeg。"
echo "应用已生成在 $output/远联.app"
