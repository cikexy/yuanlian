#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
cargo run --locked --manifest-path client/Cargo.toml --example icons
