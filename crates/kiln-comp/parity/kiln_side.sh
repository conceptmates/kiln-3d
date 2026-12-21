#!/bin/bash
# Run every <case>.kiln in DIR through kiln-comp: kiln_side.sh DIR IN.f32 W H
set -e
D=$1; IN=$2; W=$3; H=$4
# KC: the comp example binary (default: this checkout's release build, `cargo build --release -p kiln-comp --examples`).
KC=${KC:-$(cd "$(dirname "$0")/../../.." && pwd)/target/release/examples/comp}
for f in "$D"/*.kiln; do
  "$KC" apply "$f" "$IN" "$W" "$H" "${f%.kiln}.kiln.f32" || echo "FAILED $f"
done
