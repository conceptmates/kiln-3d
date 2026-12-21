# SPDX-License-Identifier: GPL-3.0-or-later
"""Export rig parity data from Blender (headless, read-only: never saves the opened file).

blender -b scene.blend --python bexport.py -- out.json [first:last:step] [max_meshes]

Per armature: bones (armature-space head / tail / roll, flags), constraints, action curves when
they are constant / linear, and per frame: object world matrix, evaluated channels, pose head /
tail in world space. Per skinned or bone-parented mesh: rest / shape keys / vertex groups and the
evaluated world-space vertices per frame. Object Track To / Damped Track: input and result matrices.
"""
import bpy, json, re, sys

argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
OUT = argv[0]
sc = bpy.context.scene
if len(argv) > 1:
    a, b, s = (int(x) for x in argv[1].split(":"))
    FRAMES = list(range(a, b + 1, s))
else:
    FRAMES = list(range(sc.frame_start, sc.frame_end + 1))
MAXMESH = int(argv[2]) if len(argv) > 2 else 1000


def m4(m):
    return [[m[r][c] for r in range(4)] for c in range(4)]


def v3(v):
    return [v[0], v[1], v[2]]


def fcurves_of(idblock):
    ad = getattr(idblock, "animation_data", None)
    if not ad or not ad.action:
        return []
    act = ad.action
    try:
        from bpy_extras import anim_utils
        cb = anim_utils.action_get_channelbag_for_slot(act, ad.action_slot)
        if cb is not None:
            return list(cb.fcurves)
    except Exception:
        pass
    return list(getattr(act, "fcurves", []))


def curve(fc):
    if fc.modifiers or fc.extrapolation != "CONSTANT":
        return None
    ks = list(fc.keyframe_points)
    interp = {k.interpolation for k in ks[:-1]} or {"LINEAR"}
    if not interp <= {"LINEAR"} and not interp <= {"CONSTANT"}:
        return None
    return {"interp": interp.pop().lower(), "keys": [[k.co[0], k.co[1]] for k in ks]}


R = {"frames": FRAMES, "fps": sc.render.fps, "armatures": [], "meshes": [], "objects": {}, "object_cons": []}
targets = set()
arms = [o for o in sc.objects if o.type == "ARMATURE"]
for o in arms:
    A = {"name": o.name, "solver": o.pose.ik_solver, "bones": [], "cons": [], "curves": None, "frames": []}
    for b in o.data.bones:
        pb = o.pose.bones[b.name]
        _, roll = bpy.types.Bone.AxisRollFromMatrix(b.matrix_local.to_3x3())
        A["bones"].append({
            "name": b.name, "parent": b.parent.name if b.parent else None,
            "head": v3(b.head_local), "tail": v3(b.tail_local), "roll": roll,
            "matrix_local": m4(b.matrix_local),
            "connect": b.use_connect, "inherit_rotation": b.use_inherit_rotation,
            "inherit_scale": b.inherit_scale.lower(), "local_location": b.use_local_location,
            "deform": b.use_deform, "bbone_segments": b.bbone_segments,
            "stiffness": [pb.ik_stiffness_x, pb.ik_stiffness_y, pb.ik_stiffness_z],
            "ik_locks": [pb.lock_ik_x, pb.lock_ik_y, pb.lock_ik_z],
            "ik_limits": [pb.use_ik_limit_x, pb.use_ik_limit_y, pb.use_ik_limit_z],
            "ik_stretch": pb.ik_stretch, "rotation_mode": pb.rotation_mode,
        })
        for c in pb.constraints:
            d = {"bone": b.name, "type": c.type, "influence": c.influence, "mute": c.mute,
                 "target": getattr(c, "target", None) and c.target.name,
                 "subtarget": getattr(c, "subtarget", ""), "head_tail": getattr(c, "head_tail", 0.0),
                 "owner_space": c.owner_space, "target_space": getattr(c, "target_space", "WORLD")}
            if c.type == "TRACK_TO":
                d.update(track=c.track_axis, up=c.up_axis, target_z=c.use_target_z)
            elif c.type == "DAMPED_TRACK":
                d.update(track=c.track_axis)
            elif c.type == "IK":
                d.update(chain=c.chain_count, use_tail=c.use_tail, iterations=c.iterations,
                         use_location=c.use_location, weight=c.weight, use_rotation=c.use_rotation,
                         orient_weight=c.orient_weight, use_stretch=c.use_stretch,
                         pole=c.pole_target.name if c.pole_target else None,
                         pole_subtarget=c.pole_subtarget, pole_angle=c.pole_angle)
                if c.pole_target and not c.pole_subtarget:
                    targets.add(c.pole_target.name)
            if d["target"] and not d["subtarget"]:
                targets.add(d["target"])
            A["cons"].append(d)
    fcs = fcurves_of(o)
    if fcs:
        cur = []
        ok = True
        for fc in fcs:
            if not fc.data_path.startswith("pose."):
                continue  # object transform curves: the exported world matrix covers them
            m = re.match(r'pose\.bones\["(.+)"\]\.(location|rotation_euler|rotation_quaternion|rotation_axis_angle|scale)$', fc.data_path)
            cv = curve(fc)
            if not m or cv is None:
                ok = False
                break
            cv.update(bone=m.group(1), prop=m.group(2), index=fc.array_index)
            cur.append(cv)
        A["curves"] = cur if ok else None
    R["armatures"].append(A)

meshes = []
for o in sc.objects:
    if o.type != "MESH":
        continue
    arm_mod = [m for m in o.modifiers if m.type == "ARMATURE" and m.object]
    pbone = o.parent and o.parent.type == "ARMATURE" and o.parent_type == "BONE"
    if not arm_mod and not pbone:
        continue
    if len(meshes) >= MAXMESH:
        continue
    for m in o.modifiers:  # in memory only: evaluate the armature + shape keys alone
        if m.type != "ARMATURE":
            m.show_viewport = False
    me = o.data
    M = {"name": o.name, "armature": arm_mod[0].object.name if arm_mod else None,
         "preserve_volume": bool(arm_mod and arm_mod[0].use_deform_preserve_volume),
         "envelopes": bool(arm_mod and arm_mod[0].use_bone_envelopes),
         "vgroups": bool(not arm_mod or arm_mod[0].use_vertex_groups),
         "arm_mods": len(arm_mod),
         "parent": o.parent.name if o.parent else None,
         "parent_bone": o.parent_bone if pbone else None,
         "parent_inverse": m4(o.matrix_parent_inverse),
         "rest": [c for v in me.vertices for c in v.co],
         "keys": [], "key_curves": None, "groups": [], "frames": []}
    if me.shape_keys and me.shape_keys.use_relative:
        kbs = list(me.shape_keys.key_blocks)
        for kb in kbs:
            M["keys"].append({"name": kb.name, "relative": kbs.index(kb.relative_key), "mute": kb.mute,
                              "vgroup": kb.vertex_group, "co": [c for p in kb.data for c in p.co]})
        kc = []
        ok = True
        for fc in fcurves_of(me.shape_keys):
            mm = re.match(r'key_blocks\["(.+)"\]\.value$', fc.data_path)
            cv = curve(fc)
            if not mm or cv is None:
                ok = False
                break
            cv.update(key=mm.group(1))
            kc.append(cv)
        M["key_curves"] = kc if ok and kc else None
    names = [g.name for g in o.vertex_groups]
    M["group_names"] = names
    M["groups"] = [[[g.group, g.weight] for g in v.groups] for v in me.vertices]
    meshes.append((o, M))
    R["meshes"].append(M)

ocons = []
for o in sc.objects:
    cs = [c for c in o.constraints if c.type in ("TRACK_TO", "DAMPED_TRACK")]
    if not cs:
        continue
    d = {"owner": o.name, "parent": o.parent.name if o.parent else None, "cons": [], "frames": []}
    for c in o.constraints:
        e = {"type": c.type, "influence": c.influence, "mute": c.mute,
             "target": c.target.name if getattr(c, "target", None) else None,
             "subtarget": getattr(c, "subtarget", ""), "head_tail": getattr(c, "head_tail", 0.0)}
        if c.type == "TRACK_TO":
            e.update(track=c.track_axis, up=c.up_axis, target_z=c.use_target_z)
        elif c.type == "DAMPED_TRACK":
            e.update(track=c.track_axis)
        if e["target"]:
            targets.add(e["target"])
        d["cons"].append(e)
    ocons.append((o, d))
    R["object_cons"].append(d)

for t in targets:
    R["objects"][t] = []

for f in FRAMES:
    sc.frame_set(f)
    dg = bpy.context.evaluated_depsgraph_get()
    for o, A in zip(arms, R["armatures"]):
        oe = o.evaluated_get(dg)
        fr = {"world": m4(oe.matrix_world), "chans": [], "head": [], "tail": [], "pose": []}
        for b in o.data.bones:
            pb = oe.pose.bones[b.name]
            rm = pb.rotation_mode
            rot = (list(pb.rotation_quaternion) if rm == "QUATERNION" else
                   list(pb.rotation_axis_angle) if rm == "AXIS_ANGLE" else list(pb.rotation_euler))
            fr["chans"].append({"loc": v3(pb.location), "mode": rm, "rot": rot, "scale": v3(pb.scale)})
            fr["head"].append(v3(oe.matrix_world @ pb.head))
            fr["tail"].append(v3(oe.matrix_world @ pb.tail))
            fr["pose"].append(m4(pb.matrix))
        A["frames"].append(fr)
    for o, M in meshes:
        oe = o.evaluated_get(dg)
        mw = oe.matrix_world
        me = oe.to_mesh()
        co = [c for v in me.vertices for c in (mw @ v.co)]
        oe.to_mesh_clear()
        kv = [kb.value for kb in o.data.shape_keys.key_blocks] if o.data.shape_keys else []
        M["frames"].append({"world": m4(mw), "basis": m4(oe.matrix_basis), "key_values": kv, "verts": co})
    for o, d in ocons:
        oe = o.evaluated_get(dg)
        pre = oe.matrix_basis.copy()
        if o.parent:
            pre = o.parent.evaluated_get(dg).matrix_world @ o.matrix_parent_inverse @ pre
        d["frames"].append({"pre": m4(pre), "world": m4(oe.matrix_world)})
    for t in targets:
        R["objects"][t].append(m4(sc.objects[t].evaluated_get(dg).matrix_world))

with open(OUT, "w") as fh:
    json.dump(R, fh)
print("exported", OUT, len(R["armatures"]), "armatures", len(R["meshes"]), "meshes", len(FRAMES), "frames")
