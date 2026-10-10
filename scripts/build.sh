#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ "$(uname -s)" == Darwin && -d /Library/Developer/CommandLineTools && -z "${DEVELOPER_DIR:-}" ]]; then
  export DEVELOPER_DIR=/Library/Developer/CommandLineTools
fi
cargo build --release --target wasm32-unknown-unknown --locked
wasm-bindgen --target web --out-dir dist/pkg --out-name korea_map target/wasm32-unknown-unknown/release/korea_3d_wgpu_map.wasm
