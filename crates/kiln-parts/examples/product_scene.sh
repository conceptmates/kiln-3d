#!/bin/bash
# End to end: "product on a podium with a lamp and a picture frame", from an empty scene, using only
# `kiln-parts add` for geometry plus IR materials / camera / lights written as .kiln lines.
set -euo pipefail
# KP: the kiln-parts binary (default: this checkout's release build). Output dir: $1, else KILN_PARTS_E2E.
KP=${KP:-$(cd "$(dirname "$0")/../../.." && pwd)/target/release/kiln-parts}
P=${1:-${KILN_PARTS_E2E:?usage: product_scene.sh OUT_DIR (or set KILN_PARTS_E2E); OUT_DIR is wiped}}
rm -rf "$P"; mkdir -p "$P/tex"
S=$P/scene.kiln

# Two small textures (stdlib-only PNG writer) to show the parts' UVs: a painting for the frame's art
# slot (UV 0..1) and a striped label for the bottle's label slot (cylindrical UV, u=0.5 faces front).
python3 -I - "$P/tex" <<'PY'
import struct, sys, zlib, math
def png(path, w, h, px):
    raw = b"".join(b"\x00" + b"".join(bytes(px(x, y)) for x in range(w)) for y in range(h))
    def chunk(t, d): return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xffffffff)
    open(path, "wb").write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
                           + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))
d = sys.argv[1]
def art(x, y):  # sunset: sky gradient, sun, two hills
    W, H = 240, 300
    t = y / H
    r, g, b = int(250 - 60 * t), int(150 + 60 * t), int(90 + 130 * t)
    if (x - 150) ** 2 + (y - 120) ** 2 < 38 ** 2: r, g, b = 255, 230, 120
    if y > 200 + 30 * math.sin(x / 40): r, g, b = 40, 110, 70
    if y > 240 + 20 * math.sin(x / 25 + 2): r, g, b = 25, 70, 50
    return (r, g, b)
png(d + "/art.png", 240, 300, art)
def label(x, y):  # cream label with a red band and a dark stripe, centred on u=0.5
    if 40 <= y < 70: return (190, 30, 40)
    if 0.42 * 512 < x < 0.58 * 512 and 90 <= y < 110: return (30, 30, 40)
    return (240, 232, 210)
png(d + "/label.png", 512, 128, label)
PY

# IR: render settings, world, materials, camera, lights.
cat > "$S" <<'EOF'
kiln 1
scene product_shot
render res=1280x720
world color=0.32,0.33,0.36 strength=1
mat floor base=0.42,0.4,0.37 rough=0.85
mat wall base=0.62,0.6,0.56 rough=0.9
mat podium base=0.86,0.86,0.85 rough=0.45
mat brass base=0.8,0.6,0.3 metal=1 rough=0.25
mat bottle_glass base=0.25,0.55,0.35 rough=0.06 transmission=0.85
mat cap base=0.55,0.06,0.05 rough=0.35
mat label base=1,1,1 rough=0.6 base_tex="tex/label.png"
mat art base=1,1,1 rough=0.7 base_tex="tex/art.png"
mat frame_wood base=0.12,0.07,0.04 rough=0.45
mat oak base=0.45,0.28,0.15 rough=0.55
mat shade base=0.08,0.2,0.45 rough=0.4
cam Cam lens=32 pos=1.25,-1.95,1.05 rot=82,0,32
light Key sun strength=3 angle=8 rot=50,0,-35
light Fill sun strength=1 angle=25 shadow=false rot=65,0,70
EOF

add() { "$KP" add "$S" "$@"; }
add plane w=8 d=6 --name Floor --mat body=floor
add cube w=6 d=0.1 h=3 --name Wall --at 0,1.25,0 --mat body=wall
add podium w=0.5 h=0.35 tiers=2 --name Podium --mat body=podium,top=brass
add bottle r=0.04 h=0.27 --name Product --at 0,0,0.35 --mat body=bottle_glass,cap=cap,label=label
add table w=0.7 d=0.5 h=0.55 --name SideTable --at 1.0,0.25,0 --mat top=oak,legs=oak
add desk_lamp arm=0.32 reach=0.28 --name Lamp --at 1.0,0.3,0.55 --rot 0,0,-65 --mat shade=shade
add picture_frame w=0.45 h=0.56 --name Picture --at -0.75,1.187,0.95 --mat frame=frame_wood,art=art
echo "--- $S"
cat "$S"
