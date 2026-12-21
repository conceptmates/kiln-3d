#!/bin/bash
# Render SSIM: Blender's own deformation vs kiln-deformed vertices (same renderer, same frame).
# render_ssim.sh <scene.blend> <frame> <kiln_verts.json> <control_verts.json> <outdir> [pct]
set -e
B=~/sdk/blender-5.3.1-linux-x64/blender
P=$(dirname "$0")
S=$1; F=$2; K=$3; C=$4; O=$5; PCT=${6:-50}
mkdir -p "$O"
$B -b "$S" --python $P/brender.py -- $F $O/blender.png - $PCT 2>&1 | grep -E "engine|cycles device|Saved"
$B -b "$S" --python $P/brender.py -- $F $O/blender2.png - $PCT 2>&1 | grep -E "Saved"
$B -b "$S" --python $P/brender.py -- $F $O/kiln.png $K $PCT 2>&1 | grep -E "Saved|Error"
$B -b "$S" --python $P/brender.py -- $F $O/control.png $C $PCT 2>&1 | grep -E "Saved|Error"
$B -b --python $P/ssim.py -- $O/blender.png $O/blender2.png $O/kiln.png $O/control.png 2>&1 | grep ssim
