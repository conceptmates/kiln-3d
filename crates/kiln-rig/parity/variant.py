# SPDX-License-Identifier: GPL-3.0-or-later
# Save a variant of a parity rig with one IK setting changed: variant.py -- out.blend key=value...
import bpy, sys
args = sys.argv[sys.argv.index("--") + 1:]
arm = bpy.data.objects["Arm"]
for kv in args[1:]:
    k, v = kv.split("=")
    if k == "stiff":
        arm.pose.bones["b1"].ik_stiffness_x = float(v)
        continue
    c = arm.pose.bones["b2"].constraints["IK"]
    setattr(c, k, type(getattr(c, k))(eval(v)))
bpy.ops.wm.save_as_mainfile(filepath=args[0])
