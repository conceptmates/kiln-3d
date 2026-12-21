# SPDX-License-Identifier: GPL-3.0-or-later
"""Render a frame with Blender's own deformation, or with kiln-deformed vertices injected.

blender -b scene.blend --python brender.py -- <frame> <out.png> [kiln_verts.json] [pct]

With kiln_verts.json (world-space vertices per mesh name from rig_parity --dump), each listed mesh
gets a static copy of its evaluated mesh whose vertices are kiln's, and loses its modifiers and
shape keys, so only kiln's deformation reaches the render. Never saves the .blend.
"""
import bpy, json, sys

a = sys.argv[sys.argv.index("--") + 1:]
frame, out = int(a[0]), a[1]
verts = json.load(open(a[2])) if len(a) > 2 and a[2] != "-" else {}
sc = bpy.context.scene
if len(a) > 3:
    sc.render.resolution_percentage = int(a[3])
sc.frame_set(frame)
dg = bpy.context.evaluated_depsgraph_get()
for name, flat in verts.items():
    ob = bpy.data.objects[name]
    me = bpy.data.meshes.new_from_object(ob.evaluated_get(dg))
    inv = ob.matrix_world.inverted()
    from mathutils import Vector
    assert len(me.vertices) * 3 == len(flat), name
    for i, v in enumerate(me.vertices):
        v.co = inv @ Vector(flat[3 * i:3 * i + 3])
    me.update()
    ob.modifiers.clear()
    ob.data = me
    ob.shape_key_clear() if ob.data.shape_keys else None
if sc.render.engine == "CYCLES":  # GPU only on the box
    pr = bpy.context.preferences.addons["cycles"].preferences
    for kind in ("OPTIX", "CUDA"):
        try:
            pr.compute_device_type = kind
            pr.get_devices()
            gpus = [d for d in pr.devices if d.type == kind]
            if gpus:
                for d in pr.devices:
                    d.use = d.type == kind
                break
        except TypeError:
            pass
    sc.cycles.device = "GPU"
    print("cycles device", pr.compute_device_type)
print("engine", sc.render.engine, sc.render.resolution_x, sc.render.resolution_y, sc.render.resolution_percentage)
sc.render.filepath = out
sc.render.image_settings.file_format = "PNG"
bpy.ops.render.render(write_still=True)
