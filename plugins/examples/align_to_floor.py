# SPDX-License-Identifier: GPL-3.0-or-later
"""Drop the selected objects onto the floor (z=0, or args z) by their bounding boxes.

kiln: selection=true args={"type":"object","properties":{"z":{"type":"number","default":0}}}
"""
from kiln_plugin import Edits


def run(scene, args):
    z = float(args.get("z", 0.0))
    e = Edits(scene)
    moved = skipped = 0
    for o in scene.selected:
        if o.bbox is None or o.parent:  # no mesh, or pos is parent-relative
            skipped += 1
            continue
        dz = z - o.min[2]
        if abs(dz) > 1e-6:
            e.set(o, pos=(o.pos[0], o.pos[1], o.pos[2] + dz))
            moved += 1
    e.log("dropped %d to z=%g, skipped %d" % (moved, z, skipped))
    return e
