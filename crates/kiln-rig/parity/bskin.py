# SPDX-License-Identifier: GPL-3.0-or-later
"""glTF skin -> bones parity data (headless, factory settings, saves nothing).

blender -b --factory-startup --python bskin.py -- in.glb out.json

Writes the first skin's bones straight from the file: the joints plus the nodes between them and
the armature node (name, parent bone, node-local matrix and inverse bind matrix, column-major), and
whether the armature node is bound (scene root or the skin's skeleton). Then the bones Blender's
glTF importer makes from it (default options, "Blender" bone heuristic): armature-space head /
tail, roll and parent.
"""
import bpy, json, struct, sys

a = sys.argv[sys.argv.index("--") + 1:]
src, out = a[0], a[1]
raw = open(src, "rb").read()
jl = struct.unpack_from("<I", raw, 12)[0]
gj = json.loads(raw[20:20 + jl])
bin_off = 20 + jl + 8
skin = gj["skins"][0]
joints = skin["joints"]
parent = {}
for i, n in enumerate(gj["nodes"]):
    for c in n.get("children", []):
        parent[c] = i
ibms = None
if "inverseBindMatrices" in skin:
    acc = gj["accessors"][skin["inverseBindMatrices"]]
    bv = gj["bufferViews"][acc["bufferView"]]
    off = bin_off + bv.get("byteOffset", 0) + acc.get("byteOffset", 0)
    ibms = [list(struct.unpack_from("<16f", raw, off + 64 * k)) for k in range(acc["count"])]

def path(n):
    out = [n]
    while out[-1] != "root":
        out.append(parent.get(out[-1], "root"))
    return out[::-1]


desc = list(joints) + ([skin["skeleton"]] if "skeleton" in skin else [])
common = None
for n in desc:
    pth = path(n)
    if common is None:
        common = pth
    else:
        k = 0
        while k < min(len(pth), len(common)) and pth[k] == common[k]:
            k += 1
        common = common[:k]
arma = common[-1]
if arma in joints:
    arma = parent.get(arma, "root")
bound = {"root"}
if "skeleton" in skin:
    sk = skin["skeleton"]
    bound.add(parent.get(sk, "root") if sk in joints else sk)
bone_nodes = []
for j in joints:
    n = j
    while n != arma:
        if n not in bone_nodes:
            bone_nodes.append(n)
        n = parent.get(n, "root")


def local(n):
    nd = gj["nodes"][n]
    if "matrix" in nd:
        return nd["matrix"]
    tx, ty, tz = nd.get("translation", [0, 0, 0])
    x, y, z, w = nd.get("rotation", [0, 0, 0, 1])
    sx, sy, sz = nd.get("scale", [1, 1, 1])
    r = [[1 - 2 * (y * y + z * z), 2 * (x * y + z * w), 2 * (x * z - y * w)],
         [2 * (x * y - z * w), 1 - 2 * (x * x + z * z), 2 * (y * z + x * w)],
         [2 * (x * z + y * w), 2 * (y * z - x * w), 1 - 2 * (x * x + y * y)]]
    cols = [[c * sx for c in r[0]], [c * sy for c in r[1]], [c * sz for c in r[2]]]
    return cols[0] + [0] + cols[1] + [0] + cols[2] + [0] + [tx, ty, tz, 1]


jdump = []
for n in bone_nodes:
    p = parent.get(n, "root")
    k = joints.index(n) if n in joints else None
    jdump.append({
        "name": gj["nodes"][n].get("name", f"node{n}"),
        "parent": bone_nodes.index(p) if p in bone_nodes else None,
        "local": local(n),
        "ibm": ibms[k] if (ibms and k is not None) else None,
    })
arma_bound = arma in bound

for o in list(bpy.data.objects):
    bpy.data.objects.remove(o)
bpy.ops.import_scene.gltf(filepath=src)
arm = next(o for o in bpy.data.objects if o.type == "ARMATURE")
mw = arm.matrix_world
bones = []
for b in arm.data.bones:
    bones.append({
        "name": b.name,
        "parent": b.parent.name if b.parent else None,
        "head": list(b.head_local), "tail": list(b.tail_local),
    })
bpy.context.view_layer.objects.active = arm
bpy.ops.object.mode_set(mode="EDIT")
rolls = {e.name: e.roll for e in arm.data.edit_bones}
bpy.ops.object.mode_set(mode="OBJECT")
for b in bones:
    b["roll"] = rolls[b["name"]]
json.dump({"joints": jdump, "bones": bones, "arma_bound": arma_bound,
           "arm_world": [[mw[r][c] for r in range(4)] for c in range(4)]}, open(out, "w"))
print("BSKIN_DONE", len(jdump), "joints", len(bones), "bones")
