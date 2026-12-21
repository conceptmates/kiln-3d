# SPDX-License-Identifier: GPL-3.0-or-later
"""Blender "With Automatic Weights" parity data (headless, never saves the opened file).

blender -b scene.blend --python bauto.py -- <mesh> <armature> out.json [glb_out]

Strips the mesh's vertex groups and armature modifiers, parents it to the armature with
automatic weights (bone heat) and writes: world-space vertices, polygons, deform bones (world
head / tail, armature-space head / tail / roll, parent), armature world matrix and Blender's
weights. With glb_out, also exports the armature and mesh as a skinned glTF (for the skin to
bone check).
"""
import bpy, json, sys, time

a = sys.argv[sys.argv.index("--") + 1:]
mesh_name, arm_name, out = a[0], a[1], a[2]
glb = a[3] if len(a) > 3 else None
sc = bpy.context.scene
ob = bpy.data.objects[mesh_name]
arm = bpy.data.objects[arm_name]
sc.frame_set(sc.frame_start)
for m in list(ob.modifiers):
    if m.type == "ARMATURE":
        ob.modifiers.remove(m)
assert not any(m.type == "SUBSURF" for m in ob.modifiers), "subsurf: limit positions not handled"
ob.vertex_groups.clear()
mw = ob.matrix_world.copy()
ob.parent = None
ob.matrix_world = mw
# Rest pose for binding, as Blender uses the rest bones (arm_head / arm_tail) anyway.
arm.data.pose_position = "REST"
bpy.ops.object.select_all(action="DESELECT")
ob.select_set(True)
arm.select_set(True)
bpy.context.view_layer.objects.active = arm
t0 = time.perf_counter()
r = bpy.ops.object.parent_set(type="ARMATURE_AUTO")
print("parent_set", r, "ms %.1f" % ((time.perf_counter() - t0) * 1e3))
mw = ob.matrix_world
verts = [list(mw @ v.co) for v in ob.data.vertices]
polys = [list(p.vertices) for p in ob.data.polygons]
bones = []
aw = arm.matrix_world
for b in arm.data.bones:
    bones.append({
        "name": b.name,
        "parent": b.parent.name if b.parent else None,
        "deform": b.use_deform,
        "head": list(b.head_local), "tail": list(b.tail_local),
        "whead": list(aw @ b.head_local), "wtail": list(aw @ b.tail_local),
        "roll": None,
        "segments": b.bbone_segments,
    })
names = {g.index: g.name for g in ob.vertex_groups}
weights = [[[names[g.group], g.weight] for g in v.groups] for v in ob.data.vertices]
# Edit-bone rolls.
bpy.ops.object.select_all(action="DESELECT")
arm.select_set(True)
bpy.context.view_layer.objects.active = arm
bpy.ops.object.mode_set(mode="EDIT")
rolls = {e.name: e.roll for e in arm.data.edit_bones}
bpy.ops.object.mode_set(mode="OBJECT")
for b in bones:
    b["roll"] = rolls[b["name"]]
arm.data.pose_position = "POSE"
json.dump({
    "mesh": mesh_name, "armature": arm_name,
    "arm_world": [[aw[r][c] for r in range(4)] for c in range(4)],
    "verts": verts, "polys": polys, "bones": bones, "weights": weights,
}, open(out, "w"))
print("BAUTO_DONE", len(verts), "verts", len(polys), "polys", len(bones), "bones")
if glb:
    bpy.ops.object.select_all(action="DESELECT")
    ob.select_set(True)
    arm.select_set(True)
    bpy.ops.export_scene.gltf(filepath=glb, export_format="GLB", use_selection=True,
                              export_animations=False, export_skins=True, export_yup=True)
    print("GLB_DONE", glb)
