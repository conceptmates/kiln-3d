# SPDX-License-Identifier: GPL-3.0-or-later
"""Metarig parity in Blender (headless, factory settings, saves nothing).

blender -b --factory-startup --python bmetarig.py -- metarig.json check out.json
blender -b --factory-startup --python bmetarig.py -- metarig.json render <blender|kiln|control> out.png

Builds the armature (bones with head / tail / roll / parent / connect) and the mesh from the JSON
of `examples/metarig_parity.rs`, parents the mesh with automatic weights and poses it.
check: Blender's weights vs kiln's (per vertex and bone), Blender's posed vertices vs kiln's.
render: EEVEE frame of Blender's deformation (blender), kiln's posed vertices (kiln), or the
rigid-weights control.
"""
import bpy, json, math, sys, time
from mathutils import Vector

a = sys.argv[sys.argv.index("--") + 1:]
d = json.load(open(a[0]))
mode, out = a[1], a[2]
variant = a[2] if mode == "render" else None
if mode == "render":
    out = a[3]

for o in list(bpy.data.objects):
    bpy.data.objects.remove(o)
sc = bpy.context.scene

me = bpy.data.meshes.new("Body")
me.from_pydata([tuple(v) for v in d["verts"]], [], [tuple(p) for p in d["polys"]])
me.update()
body = bpy.data.objects.new("Body", me)
sc.collection.objects.link(body)
mat = bpy.data.materials.new("clay")
mat.diffuse_color = (0.8, 0.62, 0.5, 1)

mat.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (0.8, 0.62, 0.5, 1)
me.materials.append(mat)
for p in me.polygons:
    p.use_smooth = True

ad = bpy.data.armatures.new("Hero")
arm = bpy.data.objects.new("Hero", ad)
sc.collection.objects.link(arm)
bpy.context.view_layer.objects.active = arm
bpy.ops.object.mode_set(mode="EDIT")
eb = {}
for b in d["bones"]:
    e = ad.edit_bones.new(b["name"])
    e.head, e.tail, e.roll = b["head"], b["tail"], b["roll"]
    eb[b["name"]] = e
for b in d["bones"]:
    if b["parent"]:
        eb[b["name"]].parent = eb[b["parent"]]
        eb[b["name"]].use_connect = b["connect"]
bpy.ops.object.mode_set(mode="OBJECT")


def bind_auto():
    bpy.ops.object.select_all(action="DESELECT")
    body.select_set(True)
    arm.select_set(True)
    bpy.context.view_layer.objects.active = arm
    t0 = time.perf_counter()
    r = bpy.ops.object.parent_set(type="ARMATURE_AUTO")
    return r, (time.perf_counter() - t0) * 1e3


def pose():
    for p in d["pose"]:
        pb = arm.pose.bones[p["bone"]]
        pb.rotation_mode = "XYZ"
        pb.rotation_euler = [math.radians(x) for x in p["euler_deg"]]
    bpy.context.view_layer.update()


if mode == "check":
    r, ms = bind_auto()
    names = {g.index: g.name for g in body.vertex_groups}
    bw = [{names[g.group]: g.weight for g in v.groups} for v in me.vertices]
    kw = [dict((n, x) for n, x in v) for v in d["kiln_weights"]]
    bones = [b["name"] for b in d["bones"]]
    mx, s, cnt, over, worst = 0.0, 0.0, 0, 0, None
    for i, (x, y) in enumerate(zip(bw, kw)):
        vm = 0.0
        for n in bones:
            e = abs(x.get(n, 0.0) - y.get(n, 0.0))
            s += e
            cnt += 1
            vm = max(vm, e)
            if e > mx:
                mx, worst = e, (i, n, x.get(n, 0.0), y.get(n, 0.0))
        over += vm > 0.01
    pose()
    dg = bpy.context.evaluated_depsgraph_get()
    ev = body.evaluated_get(dg).to_mesh()
    pv = [body.matrix_world @ v.co for v in ev.vertices]
    kp = [Vector(v) for v in d["kiln_posed"]]
    rp = [Vector(v) for v in d["rigid_posed"]]
    pe = max((p - q).length for p, q in zip(pv, kp))
    ce = max((p - q).length for p, q in zip(pv, rp))
    res = {"parent_set": list(r), "blender_ms": ms, "verts": len(me.vertices),
           "bones": len(bones), "weight_max_abs": mx, "weight_mean_abs": s / cnt,
           "verts_over_0.01": over, "worst": worst,
           "posed_max_dist": pe, "control_rigid_posed_max_dist": ce,
           "kiln_ms": d["kiln_ms"]}
    json.dump(res, open(out, "w"), indent=1)
    print("BMETARIG", json.dumps(res))
else:
    if variant in ("blender", "blender2"):
        bind_auto()
        pose()
    else:
        key = "kiln_posed" if variant == "kiln" else "rigid_posed"
        for v, p in zip(me.vertices, d[key]):
            v.co = p
        me.update()
    arm.hide_render = True
    # Camera in front (-Y), framing the rest mesh; a sun and a soft world.
    lo = Vector([min(v[i] for v in d["verts"]) for i in range(3)])
    hi = Vector([max(v[i] for v in d["verts"]) for i in range(3)])
    c = (lo + hi) / 2
    h = (hi - lo).z
    cam = bpy.data.objects.new("Cam", bpy.data.cameras.new("Cam"))
    sc.collection.objects.link(cam)
    cam.data.lens = 50
    cam.location = (c.x + 0.25 * h, c.y - 2.6 * h, c.z + 0.1 * h)
    cam.rotation_euler = (math.radians(88), 0, math.radians(5.5))
    sc.camera = cam
    sun = bpy.data.objects.new("Sun", bpy.data.lights.new("Sun", "SUN"))
    sun.data.energy = 3.0
    sun.rotation_euler = (math.radians(50), math.radians(10), math.radians(30))
    sc.collection.objects.link(sun)
    sc.world = bpy.data.worlds.new("W")
    sc.world.use_nodes = True
    sc.world.node_tree.nodes["Background"].inputs[0].default_value = (0.35, 0.38, 0.42, 1)
    sc.render.engine = "BLENDER_EEVEE"
    sc.render.resolution_x, sc.render.resolution_y = 540, 960
    sc.view_settings.view_transform = "Standard"
    sc.render.filepath = out
    bpy.ops.render.render(write_still=True)
    print("RENDER_DONE", variant, out)
