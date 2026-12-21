#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# weights_ssim.sh <scene.blend> <mesh> <armature> <frame> <kiln_weights.json> <outdir> [pct]
# Posed render with Blender's automatic weights vs the same with kiln's weights injected, plus a
# control with rigid (argmax) weights. EEVEE/Cycles on the GPU; run through timed.sh.
set -e
S=$1; M=$2; A=$3; F=$4; W=$5; O=$6; PCT=${7:-50}
B=~/sdk/blender-5.3.1-linux-x64/blender
P=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$O"
python3 -c "
import json,sys
w=json.load(open('$W'))['weights']
json.dump({'weights':[[[max(v,key=lambda e:e[1])[0],1.0]] if v else [] for v in w]},open('$O/rigid.json','w'))"
$B -b "$S" --python $P/bweights_render.py -- $M $A $F $O/blender.png auto - $PCT 2>&1 | grep -E "RENDER_DONE|Error"
$B -b "$S" --python $P/bweights_render.py -- $M $A $F $O/blender2.png auto - $PCT 2>&1 | grep -E "RENDER_DONE|Error"
$B -b "$S" --python $P/bweights_render.py -- $M $A $F $O/kiln.png json "$W" $PCT 2>&1 | grep -E "RENDER_DONE|Error"
$B -b "$S" --python $P/bweights_render.py -- $M $A $F $O/control.png json $O/rigid.json $PCT 2>&1 | grep -E "RENDER_DONE|Error"
$B -b --python $P/ssim.py -- $O/blender.png $O/blender2.png $O/kiln.png $O/control.png 2>&1 | grep ssim
