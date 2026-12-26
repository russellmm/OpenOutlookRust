#!/usr/bin/env bash
# Build the shared Leptos Rust-WASM UI bundle into apps/desktop/frontend/wasm/.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CRATE_DIR="$REPO_ROOT/apps/desktop/ui-wasm"
OUT_DIR="$REPO_ROOT/apps/desktop/frontend/wasm"
WASM_PATH="$CRATE_DIR/target/wasm32-unknown-unknown/release/oo_ui_wasm.wasm"

echo "==> Building oo-ui-wasm (wasm32-unknown-unknown --release)..."
RUSTFLAGS="--remap-path-prefix=${HOME}=/build --remap-path-prefix=${REPO_ROOT}=/src ${RUSTFLAGS:-}" \
  cargo build --release --target wasm32-unknown-unknown --manifest-path "$CRATE_DIR/Cargo.toml"

echo "==> Running wasm-bindgen -> $OUT_DIR"
wasm-bindgen --target web --no-typescript --remove-name-section --remove-producers-section --out-dir "$OUT_DIR" "$WASM_PATH"

ls -lh "$OUT_DIR/oo_ui_wasm_bg.wasm" "$OUT_DIR/oo_ui_wasm.js"
