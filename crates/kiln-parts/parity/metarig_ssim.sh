#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# metarig_ssim.sh <metarig.json> <outdir>: Blender check (weights, posed vertices) and posed EEVEE
# renders of Blender's deformation vs kiln's posed vertices vs the rigid control; run via timed.sh.
set -e
J=$1; O=$2
B=~/sdk/blender-5.3.1-linux-x64/blender
P=$(cd "$(dirname "$0")" && pwd)
R=$(cd "$(dirname "$0")/../../kiln-rig/parity" && pwd)
mkdir -p "$O"
$B -b --factory-startup --python $P/bmetarig.py -- "$J" check $O/check.json 2>&1 | grep -E "BMETARIG|Error|Warning"
for v in blender blender2 kiln control; do
  $B -b --factory-startup --python $P/bmetarig.py -- "$J" render $v $O/$v.png 2>&1 | grep -E "RENDER_DONE|Error"
done

$B -b --python $R/ssim.py -- $O/blender.png $O/blender2.png $O/kiln.png $O/control.png 2>&1 | grep ssim
