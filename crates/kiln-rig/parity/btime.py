# SPDX-License-Identifier: GPL-3.0-or-later
# Blender reference timing: ms per frame_set (whole depsgraph: rig, skinning, shape keys, rest of scene).
import bpy, sys, time
sc = bpy.context.scene
fr = list(range(sc.frame_start, sc.frame_end + 1))
for f in fr[:3]:
    sc.frame_set(f)
t = time.perf_counter()
for _ in range(3):
    for f in fr:
        sc.frame_set(f)
print(f"BTIME {(time.perf_counter() - t) * 1e3 / (3 * len(fr)):.3f} ms/frame over {len(fr)} frames")
