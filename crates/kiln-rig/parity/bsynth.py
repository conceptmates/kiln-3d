# SPDX-License-Identifier: GPL-3.0-or-later
"""Build synthetic parity rigs in a fresh Blender session and save them as new .blend files.

blender -b --factory-startup --python bsynth.py -- <outdir>

ik.blend      : two IK chains (pole + object target; bone target, no pole, use_tail off,
                rotation goal, influence 0.6) on a scaled / rotated armature, skinned cylinder
                with 4 influences, unnormalised weights and chained relative shape keys.
track.blend   : bone Track To / Damped Track (bone and object targets, head_tail, influence),
                object Track To camera and Damped Track light.
inherit.blend : all inherit_scale modes, hinge, local_location off, every rotation mode,
                non-uniform animated parent scale, rolls.
"""
import bpy, math, os, sys
from mathutils import Euler, Matrix, Vector

OUT = sys.argv[sys.argv.index("--") + 1]
os.makedirs(OUT, exist_ok=True)
bpy.context.preferences.edit.keyframe_new_interpolation_type = "LINEAR"
N = 24


def reset():
    bpy.ops.wm.read_homefile(use_empty=True)
    bpy.context.preferences.edit.keyframe_new_interpolation_type = "LINEAR"
    sc = bpy.context.scene
    sc.frame_start, sc.frame_end = 1, N
    return sc


def empty(name, loc):
    e = bpy.data.objects.new(name, None)
    bpy.context.scene.collection.objects.link(e)
    e.location = loc
    return e


def armature(name, bones, world=Matrix.Identity(4)):
    """bones: (name, parent, head, tail, roll_deg, connect, extra dict)."""
    ad = bpy.data.armatures.new(name)
    ob = bpy.data.objects.new(name, ad)
    bpy.context.scene.collection.objects.link(ob)
    ob.matrix_world = world
    bpy.context.view_layer.objects.active = ob
    bpy.ops.object.mode_set(mode="EDIT")
    for n, p, h, t, roll, conn, ex in bones:
        eb = ad.edit_bones.new(n)
        eb.head, eb.tail, eb.roll = h, t, math.radians(roll)
        if p:
            eb.parent = ad.edit_bones[p]
            eb.use_connect = conn
        for k, v in ex.items():
            setattr(eb, k, v)
    bpy.ops.object.mode_set(mode="OBJECT")
    return ob


def key(obj, path, frames_vals, index=-1):
    for f, v in frames_vals:
        if index >= 0:
            getattr(obj, path)[index] = v
        else:
            setattr(obj, path, v)
        obj.keyframe_insert(path, index=index, frame=f)


def save(sc, name):
    # Linear keys (the preference does not reach keyframe_insert in background mode).
    for a in bpy.data.actions:
        for layer in a.layers:
            for strip in layer.strips:
                for cb in strip.channelbags:
                    for fc in cb.fcurves:
                        for k in fc.keyframe_points:
                            k.interpolation = "LINEAR"
    bpy.ops.wm.save_as_mainfile(filepath=os.path.join(OUT, name))


# ------------------------------------------------------------------ ik.blend
sc = reset()
world = Matrix.Translation((0.3, -0.2, 0.1)) @ Euler((0.2, 0.1, 0.4)).to_matrix().to_4x4() @ Matrix.Diagonal((1.3, 1.3, 1.3, 1))
arm = armature("Arm", [
    ("root", None, (0, 0, 0), (0, 0, 0.5), 0, False, {}),
    ("upper", "root", (0, 0, 0.5), (0.1, 0, 1.5), 20, True, {}),
    ("lower", "upper", (0.1, 0, 1.5), (0, 0.1, 2.5), -15, True, {}),
    ("hand", "lower", (0, 0.1, 2.5), (0, 0.1, 3.0), 0, True, {}),
    ("b0", None, (1.5, 0, 0), (1.5, 0, 0.6), 5, False, {}),
    ("b1", "b0", (1.5, 0, 0.6), (1.6, 0.1, 1.3), 0, True, {}),
    ("b2", "b1", (1.6, 0.1, 1.3), (1.5, 0, 2.0), 30, True, {}),
    ("b3", "b2", (1.5, 0, 2.0), (1.5, 0, 2.4), 0, True, {}),
    ("ctrl", None, (2.3, 0.5, 1.6), (2.3, 0.5, 1.9), 0, False, {}),
], world)
goal = empty("goal", (1.0, 0.6, 2.0))
pole = empty("pole", (0.2, -2.0, 1.5))
for f in range(1, N + 1, 4):
    a = 2 * math.pi * f / N
    goal.location = (0.9 * math.cos(a), 0.6 * math.sin(a), 1.6 + 0.5 * math.sin(2 * a))
    goal.rotation_euler = (0.3 * a, 0.1, -0.2 * a)
    goal.keyframe_insert("location", frame=f)
    goal.keyframe_insert("rotation_euler", frame=f)
pb = arm.pose.bones
c = pb["lower"].constraints.new("IK")
c.target, c.pole_target, c.pole_angle, c.chain_count = goal, pole, math.radians(-90), 2
c = pb["b2"].constraints.new("IK")
c.target, c.subtarget, c.chain_count, c.use_tail = arm, "ctrl", 3, False
c.use_rotation, c.orient_weight, c.influence = True, 0.5, 0.6
pb["b1"].ik_stiffness_x = 0.4
for b in pb:
    b.rotation_mode = "XYZ"
key(pb["root"], "rotation_euler", [(1, 0.0), (N, 0.4)], 2)
key(pb["ctrl"], "location", [(1, 0.0), (12, -0.5), (N, 0.3)], 0)
key(pb["ctrl"], "rotation_euler", [(1, 0.0), (N, 0.8)], 0)
key(pb["b0"], "rotation_euler", [(1, 0.0), (N, -0.3)], 1)
# Skinned cylinder over the first chain.
bpy.ops.mesh.primitive_cylinder_add(vertices=12, radius=0.15, depth=3.0, location=(0.05, 0.05, 1.5))
cyl = bpy.context.object
cyl.name = "Skin"
bpy.ops.object.mode_set(mode="EDIT")
bpy.ops.mesh.subdivide(number_cuts=10)
bpy.ops.object.mode_set(mode="OBJECT")
cyl.matrix_world = world @ cyl.matrix_world
mw = cyl.matrix_world
groups = {n: cyl.vertex_groups.new(name=n) for n in ("root", "upper", "lower", "hand", "nobone")}
for v in cyl.data.vertices:
    z = (world.inverted() @ (mw @ v.co)).z
    for n, cz in (("root", 0.25), ("upper", 1.0), ("lower", 2.0), ("hand", 2.75)):
        w = max(0.0, 1.0 - abs(z - cz) / 0.9)
        if w > 0:
            groups[n].add([v.index], w * (0.8 if n == "lower" else 1.0), "REPLACE")
    if v.index % 7 == 0:
        groups["nobone"].add([v.index], 0.5, "REPLACE")
m = cyl.modifiers.new("Armature", "ARMATURE")
m.object = arm
cyl.shape_key_add(name="Basis")
k1 = cyl.shape_key_add(name="bulge")
k2 = cyl.shape_key_add(name="twist")
for i, p in enumerate(k1.data):
    p.co = p.co + Vector((0.05 * math.sin(i), 0.04, 0.0))
k2.relative_key = k1
for i, p in enumerate(k2.data):
    p.co = k1.data[i].co + Vector((0.0, 0.0, 0.03 * math.cos(i)))
key(k1, "value", [(1, 0.0), (N, 1.0)])
key(k2, "value", [(1, 0.2), (12, 0.9), (N, -0.3)])
k2.slider_min = -1.0
save(sc, "ik.blend")

# ------------------------------------------------------------------ track.blend
sc = reset()
arm = armature("Arm", [
    ("base", None, (0, 0, 0), (0, 0, 1), 0, False, {}),
    ("tt", "base", (0, 0, 1), (0, 0.2, 1.8), 25, True, {}),
    ("dt", "base", (0.5, 0, 1), (0.5, 0, 1.7), -40, False, {}),
    ("tt2", None, (-0.6, 0.3, 0.2), (-0.6, 0.3, 0.9), 10, False, {}),
    ("aim", None, (1.5, 1.5, 2.0), (1.5, 1.5, 2.6), 0, False, {}),
], Matrix.Translation((0.1, 0.2, -0.3)) @ Euler((0, 0, 0.5)).to_matrix().to_4x4())
tgt = empty("tgt", (2.0, -1.0, 3.0))
key(tgt, "location", [(1, 2.0), (N, -2.0)], 0)
key(tgt, "rotation_euler", [(1, 0.0), (N, 1.2)], 1)
pb = arm.pose.bones
key(pb["aim"], "location", [(1, 0.0), (N, -1.5)], 2)
key(pb["base"], "rotation_quaternion", [(1, 1.0), (N, 0.9)], 0)
key(pb["base"], "rotation_quaternion", [(1, 0.0), (N, 0.3)], 2)
c = pb["tt"].constraints.new("TRACK_TO")
c.target, c.subtarget, c.head_tail = arm, "aim", 0.5
c.track_axis, c.up_axis = "TRACK_Y", "UP_Z"
c = pb["dt"].constraints.new("DAMPED_TRACK")
c.target, c.track_axis, c.influence = tgt, "TRACK_NEGATIVE_Z", 0.7
c = pb["tt2"].constraints.new("TRACK_TO")
c.target, c.track_axis, c.up_axis, c.use_target_z = tgt, "TRACK_X", "UP_Y", True
c = pb["tt2"].constraints.new("DAMPED_TRACK")
c.target, c.subtarget, c.track_axis, c.influence = arm, "aim", "TRACK_Y", 0.4
cam = bpy.data.objects.new("Cam", bpy.data.cameras.new("Cam"))
sc.collection.objects.link(cam)
cam.location = (6, -6, 4)
key(cam, "location", [(1, 6.0), (N, -3.0)], 0)
c = cam.constraints.new("TRACK_TO")
c.target, c.track_axis, c.up_axis = tgt, "TRACK_NEGATIVE_Z", "UP_Y"
lamp = bpy.data.objects.new("Lamp", bpy.data.lights.new("Lamp", "SPOT"))
sc.collection.objects.link(lamp)
lamp.location = (-3, 2, 5)
lamp.rotation_euler = (0.3, 0.2, 0.1)
c = lamp.constraints.new("DAMPED_TRACK")
c.target, c.track_axis = tgt, "TRACK_NEGATIVE_Z"
c = lamp.constraints.new("TRACK_TO")
c.target, c.track_axis, c.up_axis, c.influence, c.use_target_z = tgt, "TRACK_NEGATIVE_Z", "UP_X", 0.5, True
save(sc, "track.blend")

# ------------------------------------------------------------------ inherit.blend
sc = reset()
bones = [("par", None, (0, 0, 0), (0, 0.3, 1.0), 15, False, {})]
modes = ["FULL", "FIX_SHEAR", "ALIGNED", "AVERAGE", "NONE", "NONE_LEGACY"]
for i, md in enumerate(modes):
    x = 0.4 * i - 1.0
    bones.append((f"s_{md}", "par", (x, 0.3, 1.0), (x, 0.5, 1.8), 10 * i, False, {"inherit_scale": md}))
    bones.append((f"c_{md}", f"s_{md}", (x, 0.5, 1.8), (x + 0.1, 0.5, 2.4), -20, True, {}))
bones += [
    ("hinge", "par", (0.0, 0.3, 1.0), (0.3, 0.3, 1.5), 0, True, {"use_inherit_rotation": False}),
    ("hinge_c", "hinge", (0.3, 0.3, 1.5), (0.6, 0.3, 1.9), 45, True, {}),
    ("noloc", "par", (0.5, 0.0, 0.5), (0.9, 0.0, 0.5), 0, False, {"use_local_location": False}),
    ("hinge_avg", "par", (-0.5, 0.0, 0.5), (-0.5, -0.4, 0.8), 0, False, {"use_inherit_rotation": False, "inherit_scale": "AVERAGE"}),
    ("hinge_fs", "par", (-0.7, 0.0, 0.5), (-0.7, -0.4, 0.8), 0, False, {"use_inherit_rotation": False, "inherit_scale": "FIX_SHEAR"}),
    ("hinge_al", "par", (-0.9, 0.0, 0.5), (-0.9, -0.4, 0.8), 0, False, {"use_inherit_rotation": False, "inherit_scale": "ALIGNED"}),
    ("down", None, (0, 0, 0), (0, 0, -1.0), 0, False, {}),
    ("down_c", "down", (0, 0, -1.0), (0.001, 0.0005, -2.0), 0, True, {}),
    ("negy", None, (0, 0, 0), (0, -1.0, 0), 30, False, {}),
    ("negy_c", "negy", (0, -1.0, 0), (0.0002, -2.0, 0.0001), 0, True, {}),
]
arm = armature("Arm", bones, Matrix.Translation((0, 0, 0.5)) @ Matrix.Diagonal((1.1, 0.9, 1.0, 1)))
pb = arm.pose.bones
rot_modes = ["QUATERNION", "AXIS_ANGLE", "XYZ", "XZY", "YXZ", "YZX", "ZXY", "ZYX"]
for i, b in enumerate(pb):
    b.rotation_mode = rot_modes[i % len(rot_modes)]
key(pb["par"], "scale", [(1, 1.0), (N, 1.6)], 0)
key(pb["par"], "scale", [(1, 1.0), (N, 0.6)], 2)
key(pb["par"], "rotation_quaternion", [(1, 1.0), (N, 0.8)], 0)
key(pb["par"], "rotation_quaternion", [(1, 0.0), (N, 0.5)], 1)
key(pb["par"], "rotation_quaternion", [(1, 0.0), (N, 0.2)], 3)
for i, b in enumerate(pb):
    if b.name == "par":
        continue
    rm = b.rotation_mode
    if rm == "QUATERNION":
        key(b, "rotation_quaternion", [(1, 0.0), (N, 0.4)], 1)
    elif rm == "AXIS_ANGLE":
        key(b, "rotation_axis_angle", [(1, 0.0), (N, 0.9)], 0)
        key(b, "rotation_axis_angle", [(1, 1.0), (N, 0.3)], 2)
    else:
        key(b, "rotation_euler", [(1, 0.0), (N, 0.5 + 0.1 * i)], 0)
        key(b, "rotation_euler", [(1, 0.0), (N, -0.4)], 1)
        key(b, "rotation_euler", [(1, 0.0), (N, 0.7)], 2)
    key(b, "location", [(1, 0.0), (N, 0.1)], 1)
    key(b, "scale", [(1, 1.0), (N, 1.2 + 0.05 * i)], 1)
save(sc, "inherit.blend")
print("synth done")
