#!/bin/sh
# Build logo.wasm into this folder. Needs: rustup target add wasm32-unknown-unknown
set -e
cd "$(dirname "$0")"
TARGET_DIR="${CARGO_TARGET_DIR:-target}"
CH="${CARGO_HOME:-$HOME/.cargo}"
RUSTFLAGS="--remap-path-prefix=$CH=/cargo --remap-path-prefix=$(pwd)=/kiln-logo -C target-feature=+simd128" \
  cargo build --release --target wasm32-unknown-unknown --target-dir "$TARGET_DIR"
cp "$TARGET_DIR/wasm32-unknown-unknown/release/kiln_logo.wasm" logo.wasm
ls -l logo.wasm
