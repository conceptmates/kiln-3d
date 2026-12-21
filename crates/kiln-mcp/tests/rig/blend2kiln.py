# SPDX-License-Identifier: GPL-3.0-or-later
"""Armatures of a .blend as kiln rig lines (headless, read-only: never saves).

blender -b scene.blend --python blend2kiln.py -- out.kiln

Per armature: `bone` lines (armature space head / tail / roll and flags), Track To / Damped Track /
IK constraints, the rest-time pose (non-identity channels without keys), and one `pose ... frame=`
line per keyframe of the action's bone curves (Euler in degrees). Bone-parented objects print as
`# boneparent <obj> <arm> <bone> pos= rot= scale=` comments: their local transform under the bone
tail (parent inverse · basis), for `obj ... parent=<arm> bone=<bone>`.
"""
import bpy, math, sys

OUT = sys.argv[sys.argv.index("--") + 1]


def num(x):
    s = f"{x:.6g}"
    return "0" if s in ("-0", "0") else s


def vec(v):
    return ",".join(num(x) for x in v)


def nm(n):
    return n if all(c.isalnum() or c in "._" for c in n) else '"' + n + '"'


def fcurves(ob):
    ad = ob.animation_data
    if not ad or not ad.action:
        return []
    from bpy_extras import anim_utils
    cb = anim_utils.action_get_channelbag_for_slot(ad.action, ad.action_slot)
    return list(cb.fcurves) if cb else []


AXES = ["TRACK_X", "TRACK_Y", "TRACK_Z", "TRACK_NEGATIVE_X", "TRACK_NEGATIVE_Y", "TRACK_NEGATIVE_Z"]
KAX = ["x", "y", "z", "-x", "-y", "-z"]


def con_line(c):
    tgt = c.target.name if c.target else None
    if not tgt:
        return None
    if getattr(c, "subtarget", ""):
        tgt = f"{tgt}.{c.subtarget}" if c.target.type == "ARMATURE" and c.target != c.id_data else c.subtarget
    out = []
    if c.type == "TRACK_TO":
        out = ["track_to", f"target={nm(tgt)}", f"track={KAX[AXES.index(c.track_axis)]}",
               f"up={c.up_axis[-1].lower()}"]
    elif c.type == "DAMPED_TRACK":
        out = ["damped_track", f"target={nm(tgt)}", f"track={KAX[AXES.index(c.track_axis)]}"]
    else:
        return None
    if c.influence != 1:
        out.append(f"influence={num(c.influence)}")
    return " ".join(out)


lines = []
for arm in [o for o in bpy.data.objects if o.type == "ARMATURE"]:
    A = arm.name
    for b in arm.data.bones:
        axis, roll = bpy.types.Bone.AxisRollFromMatrix(b.matrix_local.to_3x3())
        w = [f"bone {nm(A + '.' + b.name)}", f"head={vec(b.head_local)}", f"tail={vec(b.tail_local)}",
             f"roll={num(math.degrees(roll))}"]
        if b.parent:
            w.append(f"parent={nm(b.parent.name)}")
        if b.use_connect:
            w.append("connect")
        if not b.use_inherit_rotation:
            w.append("inherit_rotation=off")
        if b.inherit_scale != "FULL":
            w.append(f"inherit_scale={b.inherit_scale.lower()}")
        if not b.use_local_location:
            w.append("local_location=off")
        if not b.use_deform:
            w.append("deform=off")
        lines.append(" ".join(w))
    for pb in arm.pose.bones:
        for c in pb.constraints:
            if c.type == "IK" and c.target:
                t = c.subtarget or c.target.name
                w = [f"ik {nm(A + '.' + pb.name)}", f"target={nm(t)}", f"chain={c.chain_count}"]
                if c.pole_target:
                    w.append(f"pole={nm(c.pole_subtarget or c.pole_target.name)}")
                    w.append(f"pole_angle={num(math.degrees(c.pole_angle))}")
                lines.append(" ".join(w))
            else:
                l = con_line(c)
                if l:
                    lines.append(f"con {nm(A + '.' + pb.name)} {l}")
    # keys: per bone, the union of its curves' keyframes
    fcs = fcurves(arm)
    per = {}
    for fc in fcs:
        if not fc.data_path.startswith('pose.bones["'):
            continue
        bone = fc.data_path.split('"')[1]
        prop = fc.data_path.rsplit(".", 1)[1]
        per.setdefault(bone, {}).setdefault(prop, {})[fc.array_index] = fc
    keyed = set(per)
    for pb in arm.pose.bones:
        if pb.name in keyed:
            continue
        w = []
        if any(abs(x) > 1e-7 for x in pb.location):
            w.append(f"loc={vec(pb.location)}")
        if pb.rotation_mode == "QUATERNION":
            if any(abs(a - b) > 1e-7 for a, b in zip(pb.rotation_quaternion, (1, 0, 0, 0))):
                w.append(f"quat={vec(pb.rotation_quaternion)}")
        elif pb.rotation_mode != "AXIS_ANGLE" and any(abs(x) > 1e-7 for x in pb.rotation_euler):
            w.append(f"rot={vec(math.degrees(x) for x in pb.rotation_euler)}")
            if pb.rotation_mode != "XYZ":
                w.append(f"order={pb.rotation_mode}")
        if any(abs(x - 1) > 1e-7 for x in pb.scale):
            w.append(f"scale={vec(pb.scale)}")
        if w:
            lines.append(f"pose {nm(A + '.' + pb.name)} " + " ".join(w))
    for pb in arm.pose.bones:
        props = per.get(pb.name)
        if not props:
            continue
        frames = sorted({round(k.co[0], 4) for p in props.values() for fc in p.values() for k in fc.keyframe_points})
        step = all(k.interpolation == "CONSTANT" for p in props.values() for fc in p.values() for k in fc.keyframe_points)
        for f in frames:
            def val(prop, n, rest):
                cur = props.get(prop, {})
                return [cur[i].evaluate(f) if i in cur else rest[i] for i in range(n)]
            w = [f"pose {nm(A + '.' + pb.name)} frame={num(f)}"]
            if "location" in props:
                w.append(f"loc={vec(val('location', 3, pb.location))}")
            if "rotation_euler" in props:
                w.append(f"rot={vec(math.degrees(x) for x in val('rotation_euler', 3, pb.rotation_euler))}")
                if pb.rotation_mode not in ("XYZ", "QUATERNION", "AXIS_ANGLE"):
                    w.append(f"order={pb.rotation_mode}")
            if "rotation_quaternion" in props:
                w.append(f"quat={vec(val('rotation_quaternion', 4, pb.rotation_quaternion))}")
            if "scale" in props:
                w.append(f"scale={vec(val('scale', 3, pb.scale))}")
            if step:
                w.append("interp=step")
            lines.append(" ".join(w))

for o in bpy.data.objects:
    if o.parent and o.parent.type == "ARMATURE" and o.parent_type == "BONE":
        L = o.matrix_parent_inverse @ o.matrix_basis
        t, q, s = L.decompose()
        e = q.to_euler("XYZ")
        lines.append(f"# boneparent {o.name} {o.parent.name} {o.parent_bone} pos={vec(t)} "
                     f"rot={vec(math.degrees(x) for x in e)} scale={vec(s)}")
    for c in o.constraints if o.type != "ARMATURE" else []:
        l = con_line(c)
        if l:
            lines.append(f"con {nm(o.name)} {l}")

open(OUT, "w").write("\n".join(lines) + "\n")
print(f"blend2kiln: {len(lines)} lines -> {OUT}")
