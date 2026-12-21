#!/bin/sh
# Build array.wasm into this folder. Needs: rustup target add wasm32-unknown-unknown
set -e
cd "$(dirname "$0")"
TARGET_DIR="${CARGO_TARGET_DIR:-target}"
# Keep build-machine paths (cargo registry, this folder) out of the wasm's panic strings.
CH="${CARGO_HOME:-$HOME/.cargo}"
RUSTFLAGS="--remap-path-prefix=$CH=/cargo --remap-path-prefix=$(pwd)=/kiln-array" \
  cargo build --release --target wasm32-unknown-unknown --target-dir "$TARGET_DIR"
cp "$TARGET_DIR/wasm32-unknown-unknown/release/kiln_array.wasm" array.wasm
ls -l array.wasm
