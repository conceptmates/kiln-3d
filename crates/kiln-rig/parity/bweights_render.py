# SPDX-License-Identifier: GPL-3.0-or-later
"""Posed render with automatic weights from Blender or from kiln (headless, never saves).

blender -b scene.blend --python bweights_render.py -- <mesh> <armature> <frame> <out.png> <mode> [weights.json] [pct]

mode auto: strip the mesh's groups and armature modifier, parent with automatic weights (Blender).
mode json: same strip, parent with empty groups, then fill kiln's weights from weights.json.
mode orig: render the file as authored (control).
"""
import bpy, json, sys

a = sys.argv[sys.argv.index("--") + 1:]
mesh_name, arm_name, frame, out, mode = a[0], a[1], int(a[2]), a[3], a[4]
wfile = a[5] if len(a) > 5 and a[5] != "-" else None
pct = int(a[6]) if len(a) > 6 else None
sc = bpy.context.scene
if pct:
    sc.render.resolution_percentage = pct
ob = bpy.data.objects[mesh_name]
arm = bpy.data.objects[arm_name]
if mode in ("auto", "json"):
    sc.frame_set(sc.frame_start)
    for m in list(ob.modifiers):
        if m.type == "ARMATURE":
            ob.modifiers.remove(m)
    ob.vertex_groups.clear()
    mw = ob.matrix_world.copy()
    ob.parent = None
    ob.matrix_world = mw
    arm.data.pose_position = "REST"
    bpy.ops.object.select_all(action="DESELECT")
    ob.select_set(True)
    arm.select_set(True)
    bpy.context.view_layer.objects.active = arm
    kind = "ARMATURE_AUTO" if mode == "auto" else "ARMATURE_NAME"
    print("parent_set", bpy.ops.object.parent_set(type=kind))
    arm.data.pose_position = "POSE"
    if mode == "json":
        w = json.load(open(wfile))["weights"]
        assert len(w) == len(ob.data.vertices)
        groups = {g.name: g for g in ob.vertex_groups}
        for vi, vw in enumerate(w):
            for name, x in vw:
                groups[name].add([vi], x, "REPLACE")
sc.frame_set(frame)
if sc.render.engine == "CYCLES":  # GPU only on the box
    pr = bpy.context.preferences.addons["cycles"].preferences
    for kind in ("OPTIX", "CUDA"):
        try:
            pr.compute_device_type = kind
            pr.get_devices()
            if any(d.type == kind for d in pr.devices):
                for d in pr.devices:
                    d.use = d.type == kind
                sc.cycles.device = "GPU"
                break
        except TypeError:
            pass
sc.render.filepath = out
bpy.ops.render.render(write_still=True)
print("RENDER_DONE", mode, out, sc.render.engine)
