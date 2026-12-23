# SPDX-License-Identifier: GPL-3.0-or-later
"""kiln_rt: Kiln bridge runtime inside Blender 5.3.1 (factory startup, background).

The Rust compiler (kiln-bridge) emits short calls into this module; it never builds Blender data itself.
State lives in S. Every call appends to S.log / S.warn; the server returns those to Rust.
Units: metres, radians, linear colour, Z-up. Transforms arrive as [pos, rot (Euler XYZ rad), scale].
"""
import bpy, math, os, sys, time, types
from mathutils import Euler, Matrix, Quaternion, Vector

RX90 = Matrix.Rotation(math.pi / 2, 4, 'X')


class _S:
    def __init__(self):
        self.reset()

    def reset(self):
        self.sc = None
        self.assets = {}      # file -> {'nodes': {idx: info}, 'mats': {gltf idx: name}, 'imgs': {idx: name}, 'anims': {idx: [action names]}, 'objs': set()}
        self.objs = {}        # IR object name -> bpy object (the one that carries the data)
        self.drv = {}         # IR object name -> (driver bpy object, X left correction, K right correction)
        self.bones = {}       # IR joint name -> (armature object name, bone name)
        self.bone_fix = {}    # IR joint name -> the glTF importer's corrections (see _track_bone)
        self.mats = {}        # IR material name -> bpy material name
        self.meshes = {}      # IR mesh name -> bpy mesh name
        self.claimed = set()  # bpy object names kept from asset imports
        self.clips = set()    # action names wanted
        self.rest = {}        # IR object name -> importer rest basis of its driver
        self.groups = {}      # IR mesh name -> (joint names, [(first vertex, joints)], [weights]) for vertex groups
        self.fur = {}         # IR object name -> [(bpy object of its strands, their file)]
        self.flares = []      # lens flares of the compositor graph, keyed in end()
        self.log, self.warn = [], []


S = _S()


def A(msg):
    S.log.append(msg)


def W(msg):
    S.warn.append(msg)


def M(v):
    """[pos, rot (Euler XYZ, rad), scale] (or 16 row-major floats) -> Matrix."""
    if len(v) == 3:
        return Matrix.LocRotScale(Vector(v[0]), Euler(v[1], 'XYZ'), Vector(v[2]))
    return Matrix([v[0:4], v[4:8], v[8:12], v[12:16]])


def _snap_identity(m, eps=1e-5):
    for i in range(4):
        for j in range(4):
            if abs(m[i][j] - (1.0 if i == j else 0.0)) > eps:
                return m
    return Matrix.Identity(4)


# ---------------------------------------------------------------- glTF import hook (node index -> bpy data)

class _Hook:
    """glTF importer user extension: records what each glTF node / material / image / animation became."""
    cur = None

    def gather_import_node_after_hook(self, vnode, gltf_node, obj, gltf):
        if obj is not None and _Hook.cur is not None:
            _Hook.cur['rest'][obj.as_pointer()] = Matrix.LocRotScale(obj.location, obj.rotation_quaternion, obj.scale)

    def gather_import_material_after_hook(self, pymat, vertex_color, mat, gltf):
        if _Hook.cur is not None:
            idx = gltf.data.materials.index(pymat)
            _Hook.cur['mats'].setdefault(idx, mat.name)

    def gather_import_image_after_hook(self, img, blender_image, gltf):
        if _Hook.cur is not None and blender_image is not None:
            _Hook.cur['imgs'][gltf.data.images.index(img)] = blender_image.name

    def gather_import_animation_before_hook(self, anim_idx, gltf):
        if _Hook.cur is not None:
            _Hook.cur['_acts'] = set(bpy.data.actions.keys())

    def gather_import_animation_after_hook(self, anim_idx, track_name, gltf):
        if _Hook.cur is not None:
            new = set(bpy.data.actions.keys()) - _Hook.cur.get('_acts', set())
            _Hook.cur['anims'][anim_idx] = sorted(new)

    def gather_import_scene_after_animation_hook(self, gltf_scene, blender_scene, gltf):
        if _Hook.cur is None:
            return
        nodes = _Hook.cur['nodes']
        for vid, vn in gltf.vnodes.items():
            if not isinstance(vid, int):
                continue
            bo = getattr(vn, 'blender_object', None)
            arma = None
            if getattr(vn, 'bone_arma', None) is not None:
                ao = getattr(gltf.vnodes[vn.bone_arma], 'blender_object', None)
                arma = ao.name if ao else None
            nodes[vid] = {'name': gltf.data.nodes[vid].name, 'obj': bo.name if bo else None, 'ref': bo,
                          'bone': getattr(vn, 'blender_bone_name', None), 'arma': arma,
                          'is_arma': bool(getattr(vn, 'is_arma', False))}
            if nodes[vid]['bone']:   # the importer's joint -> pose bone corrections, for tracks on joints
                nodes[vid]['fix'] = tuple(getattr(vn, k).copy() for k in ('editbone_trans', 'editbone_rot', 'rotation_after', 'rotation_before'))


def _register_hook():
    mod = sys.modules.get('kiln_gltf_hook')
    if mod is None:
        mod = types.ModuleType('kiln_gltf_hook')
        mod.glTF2ImportUserExtension = _Hook
        sys.modules['kiln_gltf_hook'] = mod
    if 'kiln_gltf_hook' not in bpy.context.preferences.addons.keys():
        a = bpy.context.preferences.addons.new()
        a.module = 'kiln_gltf_hook'


# ---------------------------------------------------------------- scene lifecycle

def begin(name, fps, start, end):
    """Fresh factory-empty file (identical to a cold launch), timeline set before any import."""
    t = time.perf_counter()
    S.reset()
    bpy.ops.wm.read_factory_settings(use_empty=True)
    _register_hook()
    sc = bpy.context.scene
    sc.name = name
    S.sc = sc
    sc.render.fps = int(round(fps))
    sc.render.fps_base = sc.render.fps / fps if fps else 1.0
    sc.frame_start, sc.frame_end = start, end
    A('begin %s %.0f ms' % (name, (time.perf_counter() - t) * 1000))


def _weld(objs):
    """Weld coincident vertices of imported meshes, keeping every corner normal.
    glTF splits vertices on UV/normal seams; Line Art draws the open borders that leaves.
    A mesh whose faces or corners would change is left alone. Returns the vertices removed."""
    import bmesh
    seen, n = set(), 0
    for o in objs:
        m = o.data
        if o.type != 'MESH' or m.as_pointer() in seen:
            continue
        seen.add(m.as_pointer())
        nrm = [tuple(c.vector) for c in m.corner_normals]
        bm = bmesh.new()
        bm.from_mesh(m)
        nv, nf, nl = len(bm.verts), len(bm.faces), len(nrm)
        bmesh.ops.remove_doubles(bm, verts=bm.verts[:], dist=1e-6)
        if len(bm.verts) == nv or len(bm.faces) != nf or sum(len(f.loops) for f in bm.faces) != nl:
            bm.free()
            continue
        bm.to_mesh(m)
        bm.free()
        # faceted faces (every corner normal = face normal) become flat faces, as in a native mesh
        flat = []
        for p in m.polygons:
            fn = p.normal
            flat.append(all(fn.dot(nrm[i]) > 0.9999 for i in p.loop_indices))
        m.polygons.foreach_set('use_smooth', [not f for f in flat])
        m.normals_split_custom_set(nrm)
        # sharp marks between two flat faces change no normal, but Line Art draws them as creases
        se = m.attributes.get('sharp_edge')
        if se is not None:
            adj = [[] for _ in m.edges]
            for p in m.polygons:
                for li in p.loop_indices:
                    adj[m.loops[li].edge_index].append(p.index)
            vals = [bool(d.value) and not (len(a) == 2 and flat[a[0]] and flat[a[1]]) for d, a in zip(se.data, adj)]
            se.data.foreach_set('value', vals)
        n += nv - len(m.vertices)
    return n


def asset(file, anims, merge=False):
    """Import a glTF asset with Blender's own importer; keep only the animations the IR lists (anims = glTF indices).
    merge: weld split vertices (corner normals kept) so Line Art does not draw glTF vertex seams."""
    t = time.perf_counter()
    rec = {'nodes': {}, 'mats': {}, 'imgs': {}, 'anims': {}, 'rest': {}, 'objs': set()}
    before = {o.as_pointer() for o in bpy.data.objects}
    _Hook.cur = rec
    try:
        bpy.ops.import_scene.gltf(filepath=file, merge_vertices=bool(merge))
    finally:
        _Hook.cur = None
    rec['objs'] = {o.as_pointer() for o in bpy.data.objects} - before
    if merge:
        nw = _weld([o for o in bpy.data.objects if o.as_pointer() in rec['objs']])
        A('weld: %d vertices merged' % nw)
    S.assets[file] = rec
    want = set()
    for i in anims:
        want.update(rec['anims'].get(i, []))
    S.clips.update(want)
    n_act = 0
    for o in [o for o in bpy.data.objects if o.as_pointer() in rec['objs']]:
        ads = [o.animation_data]
        if o.type == 'MESH' and o.data.shape_keys:
            ads.append(o.data.shape_keys.animation_data)
        if o.data is not None and hasattr(o.data, 'animation_data'):
            ads.append(o.data.animation_data)
        for ad in ads:
            if ad is None:
                continue
            if ad.action is not None and ad.action.name not in want:
                ad.action = None
            for tr in list(ad.nla_tracks):
                keep = [st for st in tr.strips if st.action is not None and st.action.name in want]
                if keep and ad.action is None:
                    st = keep[0]
                    ad.action = st.action
                    if getattr(st, 'action_slot', None) is not None:
                        ad.action_slot = st.action_slot
                    ad.nla_tracks.remove(tr)
                    n_act += 1
                elif keep:
                    tr.mute = False
                else:
                    ad.nla_tracks.remove(tr)
    for col in bpy.data.collections:
        if col.name.startswith('glTF_not_exported'):
            col.hide_render = True
            lc = _layer_col(S.sc.view_layers[0].layer_collection, col.name)
            if lc:
                lc.exclude = True
            for o in col.objects:
                S.claimed.add(o.name)
    A('asset %s: %d objects, %d materials, %d actions kept, %d activated from NLA, %.0f ms'
      % (os.path.basename(file), len(rec['objs']), len(rec['mats']), len(want), n_act, (time.perf_counter() - t) * 1000))


def _layer_col(root, name):
    if root.collection.name == name:
        return root
    for ch in root.children:
        r = _layer_col(ch, name)
        if r:
            return r


def _node(file, idx):
    rec = S.assets.get(file)
    return rec['nodes'].get(idx) if rec else None


def _node_obj(file, idx):
    info = _node(file, idx)
    o = info.get('ref') if info else None
    try:
        return o if o is not None and o.name in bpy.data.objects else None
    except ReferenceError:
        return None


def end(cam):
    """Drop imported objects the IR does not have, set the active camera, go to the first frame."""
    sc = S.sc
    removed = 0
    keep_arma = set()
    for o in sc.objects:
        for md in getattr(o, 'modifiers', []):
            if md.type == 'ARMATURE' and md.object is not None:
                keep_arma.add(md.object.name)
        if o.parent is not None and o.parent.type == 'ARMATURE' and o.name in S.claimed:
            keep_arma.add(o.parent.name)
    for an, bn in S.bones.values():
        keep_arma.add(an)
    bpy.context.view_layer.update()
    imported = set()
    for rec in S.assets.values():
        imported |= rec['objs']
    for o in sorted([o for o in bpy.data.objects if o.as_pointer() in imported], key=lambda o: o.name):
        if o.name in S.claimed or o.name in keep_arma:
            continue
        for ch in o.children:
            if ch.name in S.claimed:   # keep the child's world placement
                mw = ch.matrix_world.copy()
                ch.parent = None
                ch.matrix_world = mw
        bpy.data.objects.remove(o, do_unlink=True)
        removed += 1
    if cam:
        o = S.objs.get(cam)
        if o is not None:
            sc.camera = o
            _eyes(sc, o.data)
        else:
            W('camera %s missing' % cam)
    _flare_keys(sc)
    sc.frame_set(sc.frame_start)
    A('end: %d unused imported objects removed, %d objects' % (removed, len(sc.objects)))


def timeline(fps, start, end):
    sc = S.sc
    sc.render.fps = int(round(fps))
    sc.render.fps_base = sc.render.fps / fps if fps else 1.0
    sc.frame_start, sc.frame_end = start, end


# ---------------------------------------------------------------- objects

def _link(o):
    S.sc.collection.objects.link(o)
    return o


def _parent(o, parent, L):
    """Parent to an IR object (or joint -> bone) and set the local transform."""
    p = S.objs.get(parent) if parent else None
    if parent and p is None and parent in S.bones:
        an, bn = S.bones[parent]
        arma = bpy.data.objects[an]
        o.parent = arma
        o.parent_type = 'BONE'
        o.parent_bone = bn
        pb = arma.pose.bones[bn]
        # bone parenting is relative to the bone tail; the IR is relative to the joint
        o.matrix_parent_inverse = Matrix.Translation((0, -pb.bone.length, 0))
    elif parent and p is None:
        W('%s: parent %s missing' % (o.name, parent))
        o.parent = None
    else:
        o.parent = S.drv[parent][0] if (p is not None and parent in S.drv) else p
        o.matrix_parent_inverse = Matrix.Identity(4)
    o.matrix_basis = M(L)


def _vis(o, vis):
    o.hide_render = not vis
    o.hide_viewport = not vis


def adopt(name, file, node, parent, L, vis):
    """Keep an imported object as IR object `name` (its glTF node). X = rest @ L^-1 keeps later edits exact."""
    o = _node_obj(file, node)
    if o is None:
        W('%s: glTF node %s not imported' % (name, node))
        return None
    rest = S.assets[file]['rest'].get(o.as_pointer())
    o.name = name
    if o.name != name:
        W('object name %s taken: %s' % (name, o.name))
    S.claimed.add(o.name)
    X = _snap_identity(rest @ M(L).inverted_safe()) if rest is not None else Matrix.Identity(4)
    S.objs[name] = o
    S.drv[name] = (o, X, None)
    S.rest[name] = rest
    _vis(o, vis)
    return o


def joint(name, file, node):
    info = _node(file, node)
    if not info or not info['bone'] or not info['arma']:
        W('joint %s: no bone for glTF node %s' % (name, node))
        return
    S.bones[name] = (info['arma'], info['bone'])
    S.bone_fix[name] = info.get('fix')


def empty(name, parent, L, vis):
    o = _link(bpy.data.objects.new(name, None))
    _parent(o, parent, L)
    _vis(o, vis)
    S.objs[name] = o
    S.drv[name] = (o, Matrix.Identity(4), None)
    return o


def xf(name, L):
    """Transform edit: driver.basis = X @ L @ K^-1."""
    d = S.drv.get(name)
    if d is None:
        W('xf: %s unknown' % name)
        return
    o, X, K = d
    m = X @ M(L)
    if K is not None:
        m = m @ K.inverted()
    o.matrix_basis = m


def vis(name, v):
    o = S.objs.get(name)
    if o is not None:
        _vis(o, v)
        for h, _ in S.fur.get(name, ()):     # children do not take a parent's flags in Blender
            _vis(h, v)


def reparent(name, parent, L):
    d = S.drv.get(name)
    if d is None:
        return
    o = d[0]
    _parent(o, parent, L)
    S.drv[name] = (o, Matrix.Identity(4), d[2])


def remove(name):
    o = S.objs.pop(name, None)
    d = S.drv.pop(name, None)
    for ob in {o, d[0] if d else None, *(h for h, _ in S.fur.pop(name, ()))}:
        if ob is not None and ob.name in bpy.data.objects:
            bpy.data.objects.remove(ob, do_unlink=True)


# ---------------------------------------------------------------- meshes

def mesh_asset(mname, file, node):
    o = _node_obj(file, node)
    if o is None or o.type != 'MESH':
        W('mesh %s: glTF node %s has no mesh object' % (mname, node))
        return
    me = o.data
    # One glTF node can back several IR meshes (`obj X mat=` lowered to `m~X`, or two
    # `mesh .. from f.glb#node`). Material slots live on the mesh (slot link DATA, Blender
    # material.cc BKE_object_material_get_p), so a shared datablock lets mesh_mats on one rewrite
    # the slots of all: agent test v5 product r2 :257, an emissive backdrop lit the walls. Give
    # each IR mesh its own datablock, as Blender's ID.copy() does (rna_ID.cc rna_ID_copy); the
    # arrays stay shared copy-on-write (mesh.cc mesh_copy_data), so the copy is cheap.
    if any(v == me.name for k, v in S.meshes.items() if k != mname):
        me = me.copy()
        me.name = mname
    S.meshes[mname] = me.name


def _colors(me, c):
    """Linear colour per vertex as the attribute the Color Attribute node reads (`mat vcol=true`)."""
    a = me.color_attributes.new(name='Color', type='FLOAT_COLOR', domain='POINT')
    a.data.foreach_set('color', c.ravel())
    me.color_attributes.render_color_index = 0
    me.color_attributes.active_color_index = 0


def mesh_bin(mname, path, nprims):
    """Build a mesh from Kiln's binary mesh file (written by the Rust side)."""
    import numpy as np
    raw = open(path, 'rb').read()
    hl = int.from_bytes(raw[:4], 'little')
    import json
    h = json.loads(raw[4:4 + hl])
    off = 4 + hl

    def arr(n, dt, w):
        nonlocal off
        a = np.frombuffer(raw, dtype=dt, count=n * w, offset=off)
        off += a.nbytes
        return a
    P, N, UV, F, MI, J, WT, C = [], [], [], [], [], [], [], []
    base = 0
    for i, p in enumerate(h['prims']):
        pos = arr(p['v'], '<f4', 3).reshape(-1, 3)
        nor = arr(p['v'], '<f4', 3).reshape(-1, 3) if p['n'] else None
        uv = arr(p['v'], '<f4', 2).reshape(-1, 2) if p['uv'] else None
        C.append(arr(p['v'], '<f4', 4).reshape(-1, 4) if p.get('c') else np.ones((p['v'], 4), '<f4'))
        if p.get('w'):
            J.append((base, arr(p['v'], '<u2', 4).reshape(-1, 4)))
            WT.append(arr(p['v'], '<f4', 4).reshape(-1, 4))
        idx = arr(p['i'], '<u4', 1).reshape(-1, 3)
        P.append(pos)
        N.append(nor if nor is not None else np.zeros_like(pos))
        UV.append(uv if uv is not None else np.zeros((len(pos), 2), '<f4'))
        F.append(idx + base)
        MI.append(np.full(len(idx), i, np.int32))
        base += len(pos)
    # shape keys (baked cloth): absolute positions, per primitive
    K = [arr(p['t'] * p['v'], '<f4', 3).reshape(p['t'], -1, 3) for p in h['prims'] if p.get('t')]
    P = np.concatenate(P) if P else np.zeros((0, 3), '<f4')
    F = np.concatenate(F) if F else np.zeros((0, 3), '<u4')
    me = bpy.data.meshes.new(mname)
    me.vertices.add(len(P))
    me.vertices.foreach_set('co', P.ravel())
    me.loops.add(len(F) * 3)
    me.loops.foreach_set('vertex_index', F.ravel().astype(np.int32))
    me.polygons.add(len(F))
    me.polygons.foreach_set('loop_start', np.arange(0, len(F) * 3, 3, dtype=np.int32))
    me.polygons.foreach_set('material_index', np.concatenate(MI) if MI else np.zeros(0, np.int32))
    uvl = me.uv_layers.new(name='UVMap')
    UVc = np.concatenate(UV)[F.ravel()]
    UVc[:, 1] = 1.0 - UVc[:, 1]     # glTF v-down -> Blender v-up
    uvl.data.foreach_set('uv', UVc.ravel())
    if any(p.get('c') for p in h['prims']):
        _colors(me, np.concatenate(C))
    me.update()
    me.validate()
    Nc = np.concatenate(N)[F.ravel()]
    if np.any(Nc):
        me.polygons.foreach_set('use_smooth', np.ones(len(F), bool))
        me.normals_split_custom_set(Nc.tolist())
    if K and sum(k.shape[1] for k in K) == len(me.vertices):
        K = np.concatenate(K, axis=1)
        o = bpy.data.objects.new('kiln_tmp', me)
        o.shape_key_add(name='Basis', from_mix=False)
        for i, co in enumerate(K):
            o.shape_key_add(name='t%d' % i, from_mix=False).data.foreach_set('co', co.ravel())
        bpy.data.objects.remove(o)
    S.meshes[mname] = me.name
    if J and h.get('groups'):
        S.groups[mname] = (h['groups'], J, WT)
    A('mesh %s: %d verts %d tris (native)' % (mname, len(P), len(F)))


def mesh_mats(mname, mats, gidx, tris):
    """Material per primitive. Imported meshes keep their slot layout when it still fits."""
    me = bpy.data.meshes.get(S.meshes.get(mname, ''))
    if me is None:
        return
    want = [bpy.data.materials.get(S.mats.get(m, '')) if m else None for m in mats]
    import numpy as np
    if not me.color_attributes and any(m and any(n.type == 'VERTEX_COLOR' for n in m.node_tree.nodes) for m in want):
        _colors(me, np.ones((len(me.vertices), 4), '<f4'))   # a missing attribute is black in Blender, white in Kiln
    rec_slots = None
    if gidx is not None and len(me.materials) > 0:
        # importer slots = unique glTF material indices in primitive order
        order = []
        for g in gidx:
            if g not in order:
                order.append(g)
        if len(order) == len(me.materials):
            per_slot = {}
            ok = True
            for g, m in zip(gidx, want):
                s = order.index(g)
                if s in per_slot and per_slot[s] is not m:
                    ok = False
                per_slot[s] = m
            if ok:
                rec_slots = [per_slot[i] for i in range(len(order))]
    if rec_slots is not None:
        for i, m in enumerate(rec_slots):
            me.materials[i] = m
        return
    me.materials.clear()
    uniq = []
    for m in want:
        if m not in uniq:
            uniq.append(m)
    for m in uniq:
        me.materials.append(m)
    mi = np.concatenate([np.full(t, uniq.index(m), np.int32) for t, m in zip(tris, want)]) if tris else np.zeros(0, np.int32)
    if len(mi) == len(me.polygons):
        me.polygons.foreach_set('material_index', mi)
    else:
        W('mesh %s: %d faces, primitives give %d' % (mname, len(me.polygons), len(mi)))


def mesh_obj(name, mname, parent, L, vis):
    me = bpy.data.meshes.get(S.meshes.get(mname, ''))
    if me is None:
        W('%s: mesh %s missing' % (name, mname))
    o = _link(bpy.data.objects.new(name, me))
    g = S.groups.get(mname)
    if g is not None:
        # skin weights (joints named as bones) -> vertex groups, for an Armature modifier
        names, J, WT = g
        vgs = [o.vertex_groups.new(name=n) for n in names]
        for (base, jj), ww in zip(J, WT):
            for v in range(len(jj)):
                for k in range(4):
                    if ww[v][k] > 0 and jj[v][k] < len(vgs):
                        vgs[jj[v][k]].add([base + v], float(ww[v][k]), 'ADD')
    _parent(o, parent, L)
    _vis(o, vis)
    S.objs[name] = o
    S.drv[name] = (o, Matrix.Identity(4), None)
    return o


def morph(name, weights):
    o = S.objs.get(name)
    if o is None or o.type != 'MESH' or o.data.shape_keys is None:
        return
    kb = o.data.shape_keys.key_blocks
    for i, w in enumerate(weights):
        if i + 1 < len(kb):
            kb[i + 1].value = w


def outline(name, thickness, ink, offset, flip, rim, mat_offset):
    """Inverted hull (not baked): Solidify with flipped normals and the ink material slot."""
    o = S.objs.get(name)
    if o is None or o.type != 'MESH':
        return
    m = bpy.data.materials.get(S.mats.get(ink, '')) if ink else None
    if m is not None and m.name not in [s.material.name for s in o.material_slots if s.material]:
        o.data.materials.append(m)
    md = o.modifiers.new('kiln_outline', 'SOLIDIFY')
    md.thickness, md.offset, md.use_flip_normals, md.use_rim = thickness, offset, flip, rim
    md.material_offset = mat_offset


# ---------------------------------------------------------------- materials

def mat_asset(name, file, gidx):
    rec = S.assets.get(file)
    mn = rec['mats'].get(gidx) if rec else None
    if mn is None:
        W('material %s: glTF material %s not imported' % (name, gidx))
        return
    S.mats[name] = mn


def _image(ref):
    """ref = (file, glTF image index, extracted path or None, is_data)."""
    file, idx, path, data = ref
    im = None
    rec = S.assets.get(file)
    if rec is not None and idx in rec['imgs']:
        im = bpy.data.images.get(rec['imgs'][idx])
    if im is None and path:
        im = bpy.data.images.load(path, check_existing=True)
    if im is None:
        W('image %s#%s missing' % (file, idx))
        return None
    if im.colorspace_settings.is_data != data:
        # a file may be a picture in one place and numbers in another: a datablock for each
        d = bpy.data.images.get(im.get('kiln_twin', ''))
        if d is None:
            d = im.copy()
            if data:
                d.colorspace_settings.is_data = True
            else:
                d.colorspace_settings.name = 'Linear Rec.709' if im.is_float else 'sRGB'
            im['kiln_twin'] = d.name
        im = d
    return im


def mat_graph(name, cfg, nodes, links):
    """Native material from a Kiln node graph: nodes = [(key, bl_idname, props, inputs)], links = [(a, out, b, in)]."""
    old = bpy.data.materials.get(S.mats.get(name, ''))
    m = old if old is not None and old.name.startswith('kiln:') else bpy.data.materials.new('kiln:' + name)
    nt = m.node_tree
    nt.nodes.clear()
    for key, idn, props, inputs in nodes:
        n = nt.nodes.new(idn)
        n.name = key
        for p, v in props.items():
            if p == 'image':
                n.image = _image(v)
            elif p == 'ramp':
                interp, stops = v
                cr = n.color_ramp
                cr.interpolation = interp
                while len(cr.elements) < len(stops):
                    cr.elements.new(0.5)
                while len(cr.elements) > len(stops):
                    cr.elements.remove(cr.elements[-1])
                for e, (pos, col) in zip(cr.elements, stops):
                    e.position = pos
                    e.color = col
            elif p == 'curve':
                c = n.mapping.curves[0]
                n.mapping.use_clip = False
                n.mapping.extend = 'HORIZONTAL'
                while len(c.points) < len(v):
                    c.points.new(0.5, 0.5)
                for q, xy in zip(c.points, v):
                    q.location = xy
                n.mapping.update()
            elif p == 'driver':
                # material graph `time` / `frame`: a simple expression, so it runs with scripts disabled
                fps = bpy.context.scene.render.fps / bpy.context.scene.render.fps_base
                n.outputs[0].driver_add('default_value').driver.expression = v.replace('fps', repr(fps))
            else:
                setattr(n, p, v)
        for s, v in inputs:
            if key.startswith('mg') and isinstance(s, str) and s not in n.inputs:
                continue  # material graph node: a socket Blender hides for this node's type or dimensions
            n.inputs[s].default_value = v
    for a, ao, b, bi in links:
        if b.startswith('mg') and isinstance(bi, str) and bi not in nt.nodes[b].inputs:
            continue
        nt.links.new(nt.nodes[a].outputs[ao], nt.nodes[b].inputs[bi])
    m.use_backface_culling = cfg['cull']
    m.surface_render_method = 'BLENDED' if cfg['blend'] else 'DITHERED'
    m.use_raytrace_refraction = cfg['refract']
    if cfg.get('noshadow'):
        # shadow rays see the graph's Transparent BSDF (outline ink, unlit): EEVEE needs this to
        # evaluate it in shadow maps; Cycles does it natively
        _setp(m, 'use_transparent_shadow', True, 'material %s' % name)
    if cfg.get('viewport'):
        m.diffuse_color = cfg['viewport']
    if old is not None and old is not m:
        # an asset material edited in IR: swap the native one into every slot that held it
        for me in bpy.data.meshes:
            for i, sm in enumerate(me.materials):
                if sm is old:
                    me.materials[i] = m
        for ob in bpy.data.objects:
            for sl in ob.material_slots:
                if sl.link == 'OBJECT' and sl.material is old:
                    sl.material = m
    S.mats[name] = m.name
    return m





# ---------------------------------------------------------------- lights and cameras

def _soft(L, f):
    """Brightness of an area light that fades over the part f towards its edge, at the same power (Cycles; EEVEE has no light nodes)."""
    if f <= 0.0:
        if L.get('kiln_soft'):
            # `use_nodes = False` changes nothing since 5.0: the nodes of a new lamp instead
            t = L.node_tree
            t.nodes.clear()
            t.links.new(t.nodes.new('ShaderNodeEmission').outputs[0], t.nodes.new('ShaderNodeOutputLight').inputs[0])
            del L['kiln_soft']
        return
    L['kiln_soft'] = f
    L.use_nodes = True
    t = L.node_tree
    t.nodes.clear()

    def math(op, a, b=None):
        n = t.nodes.new('ShaderNodeMath')
        n.operation = op
        for i, v in enumerate((a, b)):
            if isinstance(v, (int, float)):
                n.inputs[i].default_value = v
            elif v is not None:
                t.links.new(v, n.inputs[i])
        return n.outputs[0]

    def fade(away):
        # away from the middle: 0 there, 1 at the edge
        n = t.nodes.new('ShaderNodeMapRange')
        n.interpolation_type = 'SMOOTHSTEP'
        t.links.new(away, n.inputs['Value'])
        for k, v in (('From Min', 1.0 - f), ('From Max', 1.0), ('To Min', 1.0), ('To Max', 0.0)):
            n.inputs[k].default_value = v
        return n.outputs['Result']

    sep = t.nodes.new('ShaderNodeSeparateXYZ')
    t.links.new(t.nodes.new('ShaderNodeNewGeometry').outputs['Parametric'], sep.inputs[0])
    x, y = (math('MULTIPLY', math('SUBTRACT', sep.outputs[i], 0.5), 2.0) for i in (0, 1))
    if L.shape in ('DISK', 'ELLIPSE'):
        r = math('SQRT', math('ADD', math('MULTIPLY', x, x), math('MULTIPLY', y, y)))
        v = math('DIVIDE', fade(r), 1.0 - f + 0.3 * f * f)
    else:
        v = math('DIVIDE', math('MULTIPLY', fade(math('ABSOLUTE', x)), fade(math('ABSOLUTE', y))), (1.0 - 0.5 * f) ** 2)
    e = t.nodes.new('ShaderNodeEmission')
    t.links.new(v, e.inputs['Strength'])
    t.links.new(e.outputs[0], t.nodes.new('ShaderNodeOutputLight').inputs[0])


def _light_data(L, d):
    L.color = d['color']
    L.energy = d['energy']
    L.use_shadow = d['shadow']
    if L.type in ('POINT', 'SPOT') and hasattr(L, 'use_soft_falloff'):
        L.use_soft_falloff = d.get('soft_falloff', True)
    if L.type in ('POINT', 'SPOT', 'AREA'):
        L.shadow_soft_size = d['radius']
    if L.type == 'SUN':
        L.angle = d['angle']
    if L.type == 'SPOT':
        L.spot_size = d['cone']
        L.spot_blend = d['blend']
    if L.type == 'AREA':
        L.shape = d['shape']
        L.size = d['size'][0]
        L.size_y = d['size'][1]
        L.spread = d['spread']
        _soft(L, d.get('soft', 0.0))
    if d.get('range') is not None:
        L.use_custom_distance = True
        L.cutoff_distance = d['range']


def light(name, kind, d, src, parent, L, vis):
    """kind POINT/SUN/SPOT/AREA; src = (file, node) of an imported light or area-light empty, or None."""
    o = None
    if src is not None:
        o = adopt(name, src[0], src[1], parent, L, vis)
        if o is not None and o.type == 'EMPTY':
            # Phase 0 area lights travel as glTF empties: the light rides on the empty (+Rx90, kiln-io convention)
            e = o
            S.claimed.discard(e.name)
            e.name = name + '.rig'
            S.claimed.add(e.name)
            ld = bpy.data.lights.new(name, kind)
            lo = _link(bpy.data.objects.new(name, ld))
            lo.parent = e
            lo.matrix_parent_inverse = Matrix.Identity(4)
            lo.matrix_basis = RX90.copy()
            S.claimed.add(lo.name)
            S.objs[name] = lo
            rest = S.rest.get(name)
            X = _snap_identity(rest @ RX90 @ M(L).inverted_safe()) if rest is not None else Matrix.Identity(4)
            S.drv[name] = (e, X, RX90.copy())
            o = lo
            _vis(o, vis)
        elif o is not None and (o.type != 'LIGHT' or o.data.type != kind):
            W('%s: imported %s is not a %s light, rebuilt' % (name, o.type, kind))
            o = None
    if o is None:
        ld = bpy.data.lights.new(name, kind)
        o = _link(bpy.data.objects.new(name, ld))
        _parent(o, parent, L)
        _vis(o, vis)
        S.objs[name] = o
        S.drv[name] = (o, Matrix.Identity(4), None)
    _light_data(o.data, d)
    return o


def light_set(name, d):
    o = S.objs.get(name)
    if o is not None and o.type == 'LIGHT':
        _light_data(o.data, d)
    else:
        W('light_set: %s is not a light' % name)


def _cam_data(c, d):
    c.type = d['type']
    c.lens = d['lens']
    c.sensor_width = d['sensor']
    c.sensor_height = d.get('sensor_h', 24.0)
    c.sensor_fit = d['fit']
    c.ortho_scale = d['ortho']
    c.clip_start, c.clip_end = d['clip']
    c.shift_x, c.shift_y = d.get('shift', (0.0, 0.0))
    for k, v in d.get('pano', {}).items():
        setattr(c, k, v)
    st = d.get('stereo')
    if st:
        c.stereo.convergence_mode = st['mode']
        c.stereo.interocular_distance = st['ipd']
        c.stereo.convergence_distance = st['converge']
        c.stereo.pivot = st['pivot']
        c.stereo.use_spherical_stereo = st['spherical']
        c.stereo.use_pole_merge = st['poles'] is not None
        if st['poles']:
            c.stereo.pole_merge_angle_from, c.stereo.pole_merge_angle_to = st['poles']
    c['kiln_layout'] = st['layout'] if st else ''
    dof = d.get('dof')
    c.dof.use_dof = dof is not None
    if dof:
        c.dof.aperture_fstop = dof['fstop']
        c.dof.focus_distance = dof['focus']
        c.dof.aperture_blades = dof['blades']
        c.dof.aperture_rotation = dof['rotation']
        c.dof.aperture_ratio = dof['ratio']
        fo = dof.get('focus_obj')
        c.dof.focus_object = S.objs.get(fo) if fo else None


def cam(name, d, src, parent, L, vis):
    o = adopt(name, src[0], src[1], parent, L, vis) if src is not None else None
    if o is not None and o.type != 'CAMERA':
        W('%s: imported %s is not a camera, rebuilt' % (name, o.type))
        o = None
    if o is None:
        o = _link(bpy.data.objects.new(name, bpy.data.cameras.new(name)))
        _parent(o, parent, L)
        _vis(o, vis)
        S.objs[name] = o
        S.drv[name] = (o, Matrix.Identity(4), None)
    _cam_data(o.data, d)
    return o


def _eyes(sc, c):
    """Both eyes of a stereo camera in one picture of the scene's size, or one of them."""
    how = c.get('kiln_layout', '')
    r = sc.render
    if not how:
        return
    r.use_multiview = True
    r.views_format = 'STEREO_3D'
    for v in r.views:
        v.use = how in ('sbs', 'tb') or v.name == how
    im = r.image_settings
    im.views_format = 'STEREO_3D' if how in ('sbs', 'tb') else 'INDIVIDUAL'
    if how == 'sbs':
        r.resolution_x //= 2
        im.stereo_3d_format.display_mode = 'SIDEBYSIDE'
        im.stereo_3d_format.use_sidebyside_crosseyed = False
    elif how == 'tb':
        r.resolution_y //= 2
        im.stereo_3d_format.display_mode = 'TOPBOTTOM'


def cam_set(name, d):
    o = S.objs.get(name)
    if o is not None and o.type == 'CAMERA':
        _cam_data(o.data, d)


def markers(cuts):
    """Shots with cameras -> timeline markers bound to cameras (Blender's own camera switching)."""
    sc = S.sc
    sc.timeline_markers.clear()
    for f, cname in cuts:
        o = S.objs.get(cname)
        if o is None:
            W('shot camera %s missing' % cname)
            continue
        mk = sc.timeline_markers.new('cut_%d' % f, frame=f)
        mk.camera = o


# ---------------------------------------------------------------- animation (inline tracks)

_PATHS = {'pos': ('location', 3), 'rot': ('rotation_euler', 3), 'quat': ('rotation_quaternion', 4),
          'scale': ('scale', 3), 'focus': ('dof.focus_distance', 1), 'fstop': ('dof.aperture_fstop', 1),
          'lens': ('lens', 1), 'shift': ('shift_', 2), 'power': ('energy', 1), 'color': ('color', 3), 'vis': ('hide_render', 1),
          'radius': ('shadow_soft_size', 1), 'angle': ('angle', 1), 'cone': ('spot_size', 1), 'size': ('size', 2)}
# an inline track replaces the file clip's channels of its group on that object (IR rule)
_GROUP = {'pos': ('location',), 'rot': ('rotation_euler', 'rotation_quaternion'),
          'quat': ('rotation_euler', 'rotation_quaternion'), 'scale': ('scale',), 'vis': ('hide_render',)}
_INTERP = {'step': 'CONSTANT', 'linear': 'LINEAR', 'cubic': 'BEZIER'}


def _set(idn, path, index, v):
    if '.' in path:
        head, attr = path.rsplit('.', 1)
        obj = idn.path_resolve(head)
    else:
        obj, attr = idn, path
    if index >= 0:
        cur = getattr(obj, attr)
        cur[index] = v
    elif attr == 'hide_render':
        setattr(obj, attr, bool(v >= 0.5))
    else:
        setattr(obj, attr, v)


def _drop_fcurves(ad, paths):
    """Remove the action channels for `paths` (this object's slot only)."""
    act = ad.action if ad else None
    if act is None:
        return 0
    n = 0
    if hasattr(act, 'layers') and act.layers:
        for ly in act.layers:
            for st in ly.strips:
                cb = st.channelbag(ad.action_slot) if ad.action_slot else None
                if cb:
                    for fc in [fc for fc in cb.fcurves if fc.data_path in paths]:
                        cb.fcurves.remove(fc)
                        n += 1
    else:
        for fc in [fc for fc in getattr(act, 'fcurves', []) if fc.data_path in paths]:
            act.fcurves.remove(fc)
            n += 1
    return n


def _track_at(interp, times, values, w, fps, f):
    """Value of an IR track at frame `f` (cubic = glTF CUBICSPLINE, tangents per second)."""
    n, cub = len(times), interp == 'cubic'
    at = lambda k, j=1: values[(k * 3 + j) * w:(k * 3 + j + 1) * w] if cub else values[k * w:(k + 1) * w]
    if f <= times[0]:
        return list(at(0))
    if f >= times[-1]:
        return list(at(n - 1))
    k = max(i for i in range(n) if times[i] <= f)
    if interp == 'step':
        return list(at(k))
    span = times[k + 1] - times[k]
    u = (f - times[k]) / span
    if not cub:
        return [a + (b - a) * u for a, b in zip(at(k), at(k + 1))]
    dt = span / fps
    h = (2 * u**3 - 3 * u**2 + 1, (u**3 - 2 * u**2 + u) * dt, 3 * u**2 - 2 * u**3, (u**3 - u**2) * dt)
    return [h[0] * a + h[1] * b + h[2] * c + h[3] * d for a, b, c, d in zip(at(k), at(k, 2), at(k + 1), at(k + 1, 0))]


def _track_bone(target, prop, interp, times, values):
    """IR track on a joint -> pose bone keys, one per frame: the bone's axes differ from the joint's, so the IR curve
    cannot be copied key by key. The same corrections as the glTF importer's own clips (animation_node.py)."""
    an, bn = S.bones[target]
    fix, arma = S.bone_fix.get(target), bpy.data.objects.get(an)
    pb = arma.pose.bones.get(bn) if arma else None
    if pb is None or fix is None or prop not in ('pos', 'rot', 'quat', 'scale'):
        W('track %s.%s: not possible on a bone' % (target, prop))
        return
    et, er, after, before = fix
    path = {'pos': 'location', 'scale': 'scale'}.get(prop, 'rotation_quaternion')
    full = pb.path_from_id(path)
    if _drop_fcurves(arma.animation_data, (full,)):
        A('track %s.%s replaces the clip keys of that channel' % (target, prop))
    if path == 'rotation_quaternion':
        pb.rotation_mode = 'QUATERNION'
    fps = S.sc.render.fps / (S.sc.render.fps_base or 1.0)
    frames = sorted(set(times) | {float(f) for f in range(math.ceil(times[0]), math.floor(times[-1]) + 1)})
    w, last = _PATHS[prop][1], None
    inv = er.inverted()
    for f in frames:
        v = _track_at(interp, times, values, w, fps, f)
        if prop == 'pos':
            v = inv @ (after @ Vector(v) - et)
        elif prop == 'scale':
            v = [sum(abs(c) * x for c, x in zip(row, v)) for row in before.inverted().to_matrix()]
        else:
            q = Quaternion(v).normalized() if prop == 'quat' else Euler(v, 'XYZ').to_quaternion()
            v = inv @ after @ q @ before
            if last is not None and last.dot(v) < 0.0:
                v.negate()
            last = v.copy()
        setattr(pb, path, v)
        pb.keyframe_insert(path, frame=f)
    ad = arma.animation_data
    for fc in _fcurves(ad):
        if fc.data_path == full:
            for kp in fc.keyframe_points:
                kp.interpolation = 'CONSTANT' if interp == 'step' else 'LINEAR'
    S.clips.add(ad.action.name)


def track(target, prop, interp, times, values):
    """IR track -> keyframes (values already in Blender units/order). Cubic: (in, value, out) per key, value used."""
    o = S.objs.get(target)
    if o is None and target in S.bones:
        _track_bone(target, prop, interp, times, values)
        return
    if o is None:
        W('track %s.%s: target missing' % (target, prop))
        return
    per = 3 if interp == 'cubic' else 1
    n = len(times)
    if prop in _GROUP and _drop_fcurves(o.animation_data, _GROUP[prop]):
        A('track %s.%s replaces the clip keys of that channel' % (target, prop))
    if prop == 'morph':
        idn = o.data.shape_keys if o.type == 'MESH' else None
        if idn is None:
            W('track %s.morph: no shape keys' % target)
            return
        w = len(values) // max(1, n * per)
        paths = [('key_blocks[%d].value' % (i + 1), -1) for i in range(w)]
    else:
        path, w = _PATHS[prop]
        idn = o if prop in ('pos', 'rot', 'quat', 'scale', 'vis') else o.data
        if prop in ('focus', 'fstop'):
            path = path  # camera data dof.*
        if prop == 'quat':
            o.rotation_mode = 'QUATERNION'
        elif prop == 'rot':
            o.rotation_mode = 'XYZ'
        paths = [(path, i) for i in range(w)] if w > 1 else [(path, -1)]
        if prop == 'shift':
            paths = [('shift_x', -1), ('shift_y', -1)]
        if prop == 'size':
            paths = [('size', -1), ('size_y', -1)]
        d = S.drv.get(target)
        if prop in ('pos', 'rot', 'quat', 'scale') and d is not None and (d[2] is not None or d[1] != Matrix.Identity(4)):
            W('track %s.%s: object has an asset correction; keys set the raw basis' % (target, prop))
    # the strands of a body are hidden with it
    for idn in (idn, *((h for h, _ in S.fur.get(target, ())) if prop == 'vis' else ())):
        _keys(idn, paths, interp, times, values, w)


def _keys(idn, paths, interp, times, values, w):
    per = 3 if interp == 'cubic' else 1
    for c, (path, index) in enumerate(paths):
        for k, fr in enumerate(times):
            v = values[(k * per + (1 if per == 3 else 0)) * w + c]
            _set(idn, path, index, v)
            if index >= 0:
                idn.keyframe_insert(path, index=index, frame=fr)
            else:
                idn.keyframe_insert(path, frame=fr)
    ad = idn.animation_data
    if ad and ad.action:
        want = {p for p, _ in paths}
        for fc in _fcurves(ad):
            if fc.data_path in want:
                for kp in fc.keyframe_points:
                    kp.interpolation = _INTERP[interp]
        if per == 3:
            _cubic_handles(ad, paths, times, values, w)
        S.clips.add(ad.action.name)


def _cubic_handles(ad, paths, times, values, w):
    """IR cubic keys (glTF CUBICSPLINE: Hermite, in/out tangents per second) as FREE Bezier handles a third of
    the way to the neighbouring keys: the F-curve is then the IR spline exactly (frame is linear in the Bezier
    parameter), as kiln-io's glTF export and the native renderer play it (was: Blender's auto-clamped handles,
    which agree only for zero tangents at extremes)."""
    sc = bpy.context.scene
    fps = sc.render.fps / (sc.render.fps_base or 1.0)
    n = len(times)
    fcs = {(fc.data_path, fc.array_index): fc for fc in _fcurves(ad)}
    for c, (path, index) in enumerate(paths):
        fc = fcs.get((path, max(index, 0)))
        if fc is None:
            continue
        kps = {round(kp.co[0], 3): kp for kp in fc.keyframe_points}
        for k, fr in enumerate(times):
            kp = kps.get(round(fr, 3))
            if kp is None:
                continue
            a, v, b = (values[(k * 3 + j) * w + c] for j in range(3))
            dp = times[k] - times[k - 1] if k > 0 else (times[1] - times[0] if n > 1 else 1.0)
            dn = times[k + 1] - times[k] if k + 1 < n else dp
            kp.handle_left_type = 'FREE'
            kp.handle_right_type = 'FREE'
            kp.handle_left = (fr - dp / 3.0, v - a * dp / (3.0 * fps))
            kp.handle_right = (fr + dn / 3.0, v + b * dn / (3.0 * fps))


def _fcurves(ad):
    act = ad.action
    if hasattr(act, 'layers') and act.layers:
        out = []
        for ly in act.layers:
            for st in ly.strips:
                cb = st.channelbag(ad.action_slot) if ad.action_slot else None
                if cb:
                    out += list(cb.fcurves)
        return out
    return list(getattr(act, 'fcurves', []))



# ---------------------------------------------------------------- rigs (kiln `bone` / `pose` / `ik` / `con` lines)

_AXES = ['TRACK_X', 'TRACK_Y', 'TRACK_Z', 'TRACK_NEGATIVE_X', 'TRACK_NEGATIVE_Y', 'TRACK_NEGATIVE_Z']


def armature(name, parent, L, vis, bones):
    """An armature object from `bone` lines. bones: [{name, head, tail, roll (rad), parent, connect,
    inherit_rotation, inherit_scale (Blender enum), local_location, deform}], armature space."""
    t = time.perf_counter()
    arm = bpy.data.armatures.new(name)
    o = _link(bpy.data.objects.new(name, arm))
    _parent(o, parent, L)
    vl = bpy.context.view_layer
    prev = vl.objects.active
    vl.objects.active = o
    bpy.ops.object.mode_set(mode='EDIT')
    eb = arm.edit_bones
    for b in bones:
        e = eb.new(b['name'])
        e.head, e.tail, e.roll = b['head'], b['tail'], b['roll']
    for b in bones:
        e = eb[b['name']]
        if b['parent']:
            e.parent = eb[b['parent']]
        e.use_connect = b['connect']
        e.use_inherit_rotation = b['inherit_rotation']
        e.inherit_scale = b['inherit_scale']
        e.use_local_location = b['local_location']
        e.use_deform = b['deform']
    bpy.ops.object.mode_set(mode='OBJECT')
    vl.objects.active = prev
    _vis(o, vis)
    S.objs[name] = o
    S.drv[name] = (o, Matrix.Identity(4), None)
    A('armature %s: %d bones, %.0f ms' % (name, len(bones), (time.perf_counter() - t) * 1000))
    return o


def _con_target(c, kc):
    tgt = S.objs.get(c['target'])
    if tgt is None:
        W('constraint target %s missing' % c['target'])
        return
    kc.target = tgt
    if c.get('sub'):
        kc.subtarget = c['sub']
        if hasattr(kc, 'head_tail'):
            kc.head_tail = c.get('head_tail', 0.0)


def _con(owner, c):
    kc = owner.constraints.new(c['type'])
    _con_target(c, kc)
    if c['type'] == 'IK':
        kc.chain_count = c['chain']
        kc.use_tail = c['use_tail']
        kc.iterations = c['iterations']
        kc.use_location = c['use_position']
        kc.weight = c['weight']
        kc.use_rotation = c['use_rotation']
        kc.orient_weight = c['orient_weight']
        if c.get('pole'):
            kc.pole_target = S.objs.get(c['pole'])
            if c.get('pole_sub'):
                kc.pole_subtarget = c['pole_sub']
            kc.pole_angle = c['pole_angle']
    elif c['type'] == 'TRACK_TO':
        kc.track_axis = _AXES[c['track']]
        kc.up_axis = 'UP_' + 'XYZ'[c['up']]
        kc.use_target_z = c['target_z']
    else:
        kc.track_axis = _AXES[c['track']]
    kc.influence = c['influence']


def rig_pose(name, d):
    """Rest-time channels, bone constraints and bone keys of armature `name`.
    d: {'chans': {bone: {mode, loc, rot|quat|aa, scale}}, 'cons': [{bone, type, target, sub, ...}],
    'keys': {bone: [{f, loc?, rot?, quat?, aa?, scale?, step}]}}."""
    o = S.objs.get(name)
    if o is None or o.type != 'ARMATURE':
        W('rig %s: no armature' % name)
        return
    for bn, ch in d['chans'].items():
        pb = o.pose.bones[bn]
        pb.rotation_mode = ch['mode']
        pb.location = ch['loc']
        pb.scale = ch['scale']
        if 'rot' in ch:
            pb.rotation_euler = ch['rot']
        if 'quat' in ch:
            pb.rotation_quaternion = ch['quat']
        if 'aa' in ch:
            pb.rotation_axis_angle = ch['aa']
    for c in d['cons']:
        _con(o.pose.bones[c['bone']], c)
    paths = (('loc', 'location'), ('rot', 'rotation_euler'), ('quat', 'rotation_quaternion'),
             ('aa', 'rotation_axis_angle'), ('scale', 'scale'))
    step = {}
    n = 0
    for bn, ks in d['keys'].items():
        pb = o.pose.bones[bn]
        for k in ks:
            for key, path in paths:
                if key in k:
                    setattr(pb, path, k[key])
                    pb.keyframe_insert(path, frame=k['f'])
                    n += 1
            step[(bn, k['f'])] = k['step']
    ad = o.animation_data
    if ad and ad.action:
        for fc in _fcurves(ad):
            if not fc.data_path.startswith('pose.bones["'):
                continue
            bn = fc.data_path.split('"')[1]
            for kp in fc.keyframe_points:
                kp.interpolation = 'CONSTANT' if step.get((bn, kp.co[0]), False) else 'LINEAR'
        S.clips.add(ad.action.name)
    A('rig %s: %d channels, %d constraints, %d bone keys' % (name, len(d['chans']), len(d['cons']), n))


def arm_mod(name, arm):
    """Skin object `name` by armature `arm` (vertex groups named as its bones)."""
    o, a = S.objs.get(name), S.objs.get(arm)
    if o is None or a is None:
        W('armature= %s on %s: missing' % (arm, name))
        return
    m = o.modifiers.new('Armature', 'ARMATURE')
    m.object = a
    m.use_vertex_groups = True
    m.use_bone_envelopes = False
    while o.modifiers[0] != m:
        o.modifiers.move(len(o.modifiers) - 1, 0)
    _fur_follow(name)


def bone_parent(name, arm, bone, L):
    """`obj ... parent=<arm> bone=<bone>`: Blender bone parenting, relative to the bone tail."""
    o, a = S.objs.get(name), S.objs.get(arm)
    if o is None or a is None or bone not in a.data.bones:
        W('%s: bone %s.%s missing' % (name, arm, bone))
        return
    o.parent = a
    o.parent_type = 'BONE'
    o.parent_bone = bone
    o.matrix_parent_inverse = Matrix.Identity(4)
    o.matrix_basis = M(L)
    S.drv[name] = (o, Matrix.Identity(4), None)


def obj_cons(name, cons):
    """Object Track To / Damped Track (`con <obj> ...`)."""
    o = S.objs.get(name)
    if o is None:
        W('con %s: missing' % name)
        return
    for c in cons:
        _con(o, c)

# ---------------------------------------------------------------- world, render, compositor, line art

def _fog_density(nt, vol, density, noise=None, height=0.0, base=0.0, soft=0.0, shape='BOX'):
    """Density of Principled Volume `vol`: a number, or nodes for height fog, uneven drifting fog and soft edges
    (the same formulas as Kiln's renderer, shaders.metal kv_noise / kiln_body_density)."""
    def node(idn, **props):
        n = nt.nodes.new(idn)
        for k, v in props.items():
            setattr(n, k, v)
        return n

    def math(op, *args):
        n = node('ShaderNodeMath', operation=op)
        for i, a in enumerate(args):
            if isinstance(a, bpy.types.NodeSocket):
                nt.links.new(a, n.inputs[i])
            else:
                n.inputs[i].default_value = a
        return n.outputs[0]

    def smooth(x, lo, hi, top):
        n = node('ShaderNodeMapRange', interpolation_type='SMOOTHSTEP')
        nt.links.new(x, n.inputs['Value'])
        for k, v in (('From Min', lo), ('From Max', hi), ('To Min', 0.0), ('To Max', top)):
            n.inputs[k].default_value = v
        return n.outputs['Result']

    for ln in list(nt.links):
        if ln.to_socket == vol.inputs['Density']:
            nt.links.remove(ln)
    vol.inputs['Density'].default_value = density
    d = None
    pos = node('ShaderNodeNewGeometry').outputs['Position'] if noise or height > 0 else None
    if height > 0:
        sep = node('ShaderNodeSeparateXYZ')
        nt.links.new(pos, sep.inputs[0])
        up = math('MAXIMUM', math('SUBTRACT', sep.outputs['Z'], base), 0.0)
        d = math('EXPONENT', math('MULTIPLY', up, -1.0 / height))
    if noise:
        amount, size, wind = noise[0], noise[1], noise[2:5]
        off = node('ShaderNodeVectorMath', operation='SUBTRACT')
        nt.links.new(pos, off.inputs[0])
        rd = S.sc.render
        for i, w in enumerate(wind):
            if w:
                dr = off.inputs[1].driver_add('default_value', i).driver
                dr.type = 'SCRIPTED'
                dr.expression = 'frame * %.9g' % (w * rd.fps_base / rd.fps)
        tex = node('ShaderNodeTexNoise')
        nt.links.new(off.outputs[0], tex.inputs['Vector'])
        for k, v in (('Scale', 1.0 / size), ('Detail', 2.0), ('Roughness', 0.5), ('Lacunarity', 2.0), ('Distortion', 0.0)):
            tex.inputs[k].default_value = v
        fac = next(o for o in tex.outputs if o.name in ('Fac', 'Factor'))
        n = math('MULTIPLY_ADD', smooth(fac, 0.35, 0.65, 2.0), amount, 1.0 - amount)
        d = n if d is None else math('MULTIPLY', d, n)
    if soft > 0:
        tc = node('ShaderNodeTexCoord')
        q = node('ShaderNodeVectorMath', operation='MULTIPLY_ADD')
        nt.links.new(tc.outputs['Generated'], q.inputs[0])
        q.inputs[1].default_value = (2.0, 2.0, 2.0)
        q.inputs[2].default_value = (-1.0, -1.0, -1.0)
        sep = node('ShaderNodeSeparateXYZ')
        nt.links.new(q.outputs[0], sep.inputs[0])
        x, y, z = (math('ABSOLUTE', o) for o in sep.outputs)
        if shape == 'BOX':
            far = math('MAXIMUM', math('MAXIMUM', x, y), z)
        else:
            r2 = math('ADD', math('MULTIPLY', x, x), math('MULTIPLY', y, y))
            far = (math('SQRT', math('ADD', r2, math('MULTIPLY', z, z))) if shape == 'BALL'
                   else math('MAXIMUM', math('SQRT', r2), z))
        e = smooth(math('SUBTRACT', 1.0, far), 0.0, soft, 1.0)
        d = e if d is None else math('MULTIPLY', d, e)
    if d is not None:
        nt.links.new(math('MULTIPLY', d, density), vol.inputs['Density'])


def mat_volume(name, c):
    """`mat volume=`: a Principled Volume and no surface."""
    old = bpy.data.materials.get(S.mats.get(name, ''))
    m = old if old is not None and old.name.startswith('kiln:') else bpy.data.materials.new('kiln:' + name)
    m.use_nodes = True
    nt = m.node_tree
    nt.nodes.clear()
    out = nt.nodes.new('ShaderNodeOutputMaterial')
    vol = nt.nodes.new('ShaderNodeVolumePrincipled')
    vol.inputs['Color'].default_value = (*c['color'], 1.0)
    vol.inputs['Anisotropy'].default_value = c['aniso']
    nt.links.new(vol.outputs['Volume'], out.inputs['Volume'])
    _fog_density(nt, vol, c['density'], c['noise'], soft=c['soft'], shape=c['shape'])
    S.mats[name] = m.name


def _strand_file(path):
    """The arrays of a strands file (kiln-bridge/src/strands.rs `Bin`)."""
    import json
    import numpy as np
    raw = open(path, 'rb').read()
    hl = int.from_bytes(raw[:4], 'little')
    h = json.loads(raw[4:4 + hl])
    off = 4 + hl
    n, nv = h['n'], h['verts']
    for k, t, c in (('pos', '<f4', nv * 3), ('shade', '<f4', nv), ('rad', '<f4', 0 if h['blade'] else nv),
                    ('uv', '<f4', n * 2), ('bary', '<f4', n * 2), ('rest', '<f4', h['rest'] * 3),
                    ('faces', '<u4', h['faces'] * 3), ('tri', '<u4', n * 3)):
        h[k] = np.frombuffer(raw, t, c, off)
        off += h[k].nbytes
    return h


def strands(name, obj, path, look):
    """`strands <obj>`: hair curves with a Principled Hair BSDF, or a mesh of blades with the object's material."""
    import numpy as np
    h = _strand_file(path)
    nv, p = h['verts'], S.objs[obj]
    src = bpy.data.materials.get(S.mats.get(look.get('mat') or '', ''))
    if src is None and p.type == 'MESH' and len(p.data.materials):   # the material came with the file
        src = p.data.materials[min(look.get('part', 0), len(p.data.materials) - 1)]
    m = src.copy() if src else bpy.data.materials.new(name)
    m.name = name
    m.use_nodes = True
    nt = m.node_tree
    _at_root(nt)
    if h['blade']:
        F = h['faces'].astype(np.int32)
        da = bpy.data.meshes.new(name)
        da.vertices.add(nv)
        da.vertices.foreach_set('co', h['pos'])
        da.loops.add(len(F))
        da.loops.foreach_set('vertex_index', F)
        da.polygons.add(len(F) // 3)
        da.polygons.foreach_set('loop_start', np.arange(0, len(F), 3, dtype=np.int32))
        da.polygons.foreach_set('use_smooth', np.ones(len(F) // 3, bool))
        da.update()
        for n in [n for n in nt.nodes if n.type in ('BSDF_PRINCIPLED', 'BSDF_TRANSLUCENT')]:
            c = n.inputs['Base Color' if n.type == 'BSDF_PRINCIPLED' else 'Color']
            _times_shade(nt, c)
    else:
        da = bpy.data.hair_curves.new(name)
        da.add_curves([h['points']] * h['n'])
        da.points.foreach_set('position', h['pos'])
        a = da.attributes.get('radius') or da.attributes.new('radius', 'FLOAT', 'POINT')
        a.data.foreach_set('value', h['rad'])
        skin = next((n for n in nt.nodes if n.type == 'BSDF_PRINCIPLED'), None)
        color, link = (*look.get('color', [0.8] * 3), 1.0), None
        if skin is not None:
            base = skin.inputs['Base Color']
            color, link = tuple(base.default_value), base.links[0].from_socket if base.is_linked else None
        rough = look['rough'] if 'rough' in look else skin.inputs['Roughness'].default_value if skin is not None else 0.5
        for n in [n for n in nt.nodes if n.type == 'OUTPUT_MATERIAL']:
            nt.nodes.remove(n)
        out = nt.nodes.new('ShaderNodeOutputMaterial')
        b = nt.nodes.new('ShaderNodeBsdfHairPrincipled')
        b.model = 'CHIANG'
        b.parametrization = 'COLOR'
        b.inputs['Color'].default_value = color
        if link is not None:
            nt.links.new(link, b.inputs['Color'])
        b.inputs['Roughness'].default_value = rough
        b.inputs['Radial Roughness'].default_value = rough
        b.inputs['Coat'].default_value = 0.0
        for k in ('Random Color', 'Random Roughness'):
            if k in b.inputs:
                b.inputs[k].default_value = 0.0
        _times_shade(nt, b.inputs['Color'])
        nt.links.new(b.outputs['BSDF'], out.inputs['Surface'])
        if hasattr(S.sc, 'cycles_curves'):
            S.sc.cycles_curves.shape = 'RIBBONS'
    _strand_attr(da, h, 'kiln_shade', 'FLOAT', h['shade'], per_point=True)
    uv = np.zeros((h['n'], 3), '<f4')
    uv[:, 0], uv[:, 1] = h['uv'][0::2], 1.0 - h['uv'][1::2]     # glTF v-down -> Blender v-up
    _strand_attr(da, h, 'kiln_uv', 'FLOAT_VECTOR', uv)
    da.materials.append(m)
    o = _link(bpy.data.objects.new(name, da))
    o.parent = p
    o.matrix_parent_inverse = Matrix.Identity(4)
    o.hide_render, o.hide_viewport = p.hide_render, p.hide_viewport
    o.visible_camera, o.visible_shadow = p.visible_camera, p.visible_shadow
    S.fur.setdefault(obj, []).append((o, path))
    _fur_follow(obj)
    A('strands %s: %d on %s' % (name, h['n'], obj))


def _strand_attr(da, h, name, kind, v, per_point=False):
    """One value per strand (or point) as an attribute of hair curves or of a mesh of blades."""
    import numpy as np
    domain = 'POINT'
    if not per_point:
        if h['blade']:
            v = np.repeat(v, h['verts'] // max(1, h['n']), axis=0)
        else:
            domain = 'CURVE'
    a = da.attributes.new(name, kind, domain)
    a.data.foreach_set('vector' if kind == 'FLOAT_VECTOR' else 'value', np.ascontiguousarray(v).ravel())


def _at_root(nt):
    """Textures of a strand's material are read at the root of the strand; it has no vertex colours (white)."""
    at = nt.nodes.new('ShaderNodeAttribute')
    at.attribute_name = 'kiln_uv'
    for n in list(nt.nodes):
        if n.type == 'UVMAP':
            for l in list(n.outputs[0].links):
                nt.links.new(at.outputs['Vector'], l.to_socket)
        elif n.type == 'TEX_IMAGE' and not n.inputs['Vector'].is_linked:
            nt.links.new(at.outputs['Vector'], n.inputs['Vector'])
        elif n.type == 'VERTEX_COLOR':
            for l in [l for s in n.outputs for l in s.links]:
                to = l.to_socket
                nt.links.remove(l)
                if hasattr(to, 'default_value'):
                    to.default_value = 1.0 if isinstance(to.default_value, float) else [1.0] * len(to.default_value)


def _fur_follow(body):
    """Strands on a body that bends (armature, shape keys): every strand moves with the triangle it is rooted on, in
    the same frame as Kiln's own renderers use (edge 1, normal, their cross product)."""
    import numpy as np
    p = S.objs[body]
    if p.type != 'MESH' or not (p.data.shape_keys or any(m.type == 'ARMATURE' for m in p.modifiers)):
        return
    for o, path in S.fur.get(body, ()):
        if 'kiln_fur' in o.modifiers:
            continue
        h = _strand_file(path)
        rest, tri = h['rest'].reshape(-1, 3), h['tri'].reshape(-1, 3).astype(np.int64)
        c0 = rest[tri[:, 0]]
        e1, e2 = rest[tri[:, 1]] - c0, rest[tri[:, 2]] - c0
        unit = lambda v: v / np.maximum(np.linalg.norm(v, axis=1, keepdims=True), 1e-15)
        fn, ft = unit(np.cross(e1, e2)), unit(e1)
        fb = np.cross(fn, ft)
        bary = np.zeros((h['n'], 3), '<f4')
        bary[:, 0], bary[:, 1] = h['bary'][0::2], h['bary'][1::2]
        per = h['verts'] // max(1, h['n'])
        d = h['pos'].reshape(-1, per, 3) - (c0 + e1 * bary[:, :1] + e2 * bary[:, 1:2])[:, None]
        local = np.stack([np.einsum('spk,sk->sp', d, a) for a in (ft, fb, fn)], axis=2).astype('<f4')
        if len(p.data.vertices) != len(rest):       # the importer welded or dropped some: the nearest one at rest
            from mathutils.kdtree import KDTree
            kd = KDTree(len(p.data.vertices))
            for i, v in enumerate(p.data.vertices):
                kd.insert(v.co, i)
            kd.balance()
            near = np.zeros(len(rest), np.int64)
            far = 0.0
            for i in np.unique(tri):
                _, near[i], dist = kd.find(rest[i])
                far = max(far, dist)
            if far > 1e-3 * max(p.dimensions):
                W('strands on %s stay at rest: its mesh has other vertices in Blender' % body)
                continue
            tri = near[tri]
        da = o.data
        _strand_attr(da, h, 'kiln_local', 'FLOAT_VECTOR', local, per_point=True)
        _strand_attr(da, h, 'kiln_bary', 'FLOAT_VECTOR', bary)
        for k in range(3):
            _strand_attr(da, h, 'kiln_v%d' % k, 'INT', tri[:, k].astype(np.int32))
        m = o.modifiers.new('kiln_fur', 'NODES')
        m.node_group = _fur_nodes(p)


def _fur_nodes(body):
    """Geometry nodes: position = root on the bent triangle + kiln_local in the triangle's frame."""
    ng = bpy.data.node_groups.new('kiln:fur ' + body.name, 'GeometryNodeTree')
    for way in ('INPUT', 'OUTPUT'):
        ng.interface.new_socket('Geometry', in_out=way, socket_type='NodeSocketGeometry')

    def node(kind, **props):
        n = ng.nodes.new(kind)
        for k, v in props.items():
            setattr(n, k, v)
        return n

    def math(op, *args):
        n = node('ShaderNodeVectorMath', operation=op)
        for s, a in zip([s for s in n.inputs if s.enabled], args):
            ng.links.new(a, s)
        return next(s for s in n.outputs if s.enabled)

    def named(name, kind):
        n = node('GeometryNodeInputNamedAttribute', data_type=kind)
        n.inputs['Name'].default_value = name
        return next(s for s in n.outputs if s.enabled)

    def xyz(v):
        n = node('ShaderNodeSeparateXYZ')
        ng.links.new(v, n.inputs[0])
        return n.outputs

    def times(v, k):
        n = node('ShaderNodeVectorMath', operation='SCALE')
        ng.links.new(v, n.inputs['Vector'])
        ng.links.new(k, n.inputs['Scale'])
        return n.outputs['Vector']

    info = node('GeometryNodeObjectInfo', transform_space='ORIGINAL')
    info.inputs['Object'].default_value = body
    at = node('GeometryNodeInputPosition').outputs[0]
    v = []
    for k in range(3):
        n = node('GeometryNodeSampleIndex', data_type='FLOAT_VECTOR', domain='POINT')
        ng.links.new(info.outputs['Geometry'], n.inputs['Geometry'])
        ng.links.new(at, next(s for s in n.inputs if s.enabled and s.name == 'Value'))
        ng.links.new(named('kiln_v%d' % k, 'INT'), n.inputs['Index'])
        v.append(next(s for s in n.outputs if s.enabled))
    e1, e2 = math('SUBTRACT', v[1], v[0]), math('SUBTRACT', v[2], v[0])
    ft, fn = math('NORMALIZE', e1), math('NORMALIZE', math('CROSS_PRODUCT', e1, e2))
    fb = math('CROSS_PRODUCT', fn, ft)
    b, l = xyz(named('kiln_bary', 'FLOAT_VECTOR')), xyz(named('kiln_local', 'FLOAT_VECTOR'))
    pos = v[0]
    for a, k in ((e1, b[0]), (e2, b[1]), (ft, l[0]), (fb, l[1]), (fn, l[2])):
        pos = math('ADD', pos, times(a, k))
    gi, go, sp = node('NodeGroupInput'), node('NodeGroupOutput'), node('GeometryNodeSetPosition')
    ng.links.new(gi.outputs[0], sp.inputs['Geometry'])
    ng.links.new(pos, sp.inputs['Position'])
    ng.links.new(sp.outputs['Geometry'], go.inputs[0])
    return ng


def _times_shade(nt, sock):
    """Multiply a colour input by the per-point attribute `kiln_shade`."""
    at = nt.nodes.new('ShaderNodeAttribute')
    at.attribute_name = 'kiln_shade'
    mx = nt.nodes.new('ShaderNodeVectorMath')
    mx.operation = 'MULTIPLY'
    if sock.is_linked:
        nt.links.new(sock.links[0].from_socket, mx.inputs[0])
    else:
        mx.inputs[0].default_value = sock.default_value[:3]
    nt.links.new(at.outputs['Fac'], mx.inputs[1])
    nt.links.new(mx.outputs[0], sock)


def world(color, strength, hdri, rot, reflect=0.0, fog=None, more=None):
    sc = S.sc
    more = more or {}
    if hasattr(sc, 'cycles'):
        sc.cycles.volume_bounces = int(more.get('bounces', 0))
    wo = bpy.data.worlds.new('World')
    sc.world = wo
    nt = wo.node_tree
    bg = nt.nodes.get('Background')
    if bg is None:
        nt.nodes.clear()
        out = nt.nodes.new('ShaderNodeOutputWorld')
        bg = nt.nodes.new('ShaderNodeBackground')
        nt.links.new(bg.outputs[0], out.inputs[0])
    bg.inputs['Strength'].default_value = strength
    if hdri:
        env = nt.nodes.new('ShaderNodeTexEnvironment')
        env.name = 'HDRI'
        env.image = bpy.data.images.load(hdri, check_existing=True)
        tc = nt.nodes.new('ShaderNodeTexCoord')
        mp = nt.nodes.new('ShaderNodeMapping')
        mp.name = 'HDRI_MAP'
        mp.inputs['Rotation'].default_value = rot
        nt.links.new(tc.outputs['Generated'], mp.inputs['Vector'])
        nt.links.new(mp.outputs['Vector'], env.inputs['Vector'])
        nt.links.new(env.outputs['Color'], bg.inputs['Color'])
    else:
        bg.inputs['Color'].default_value = (*color, 1.0)
    if reflect > 0 and not hdri:
        # Kiln `world reflect=`: glossy rays see a soft studio sky (bright overhead, dim below),
        # the camera and diffuse/shadow rays the plain colour, so polished metal reads as metal
        out = next(n for n in nt.nodes if n.type == 'OUTPUT_WORLD')
        lp = nt.nodes.new('ShaderNodeLightPath')
        tc = nt.nodes.new('ShaderNodeTexCoord')
        sep = nt.nodes.new('ShaderNodeSeparateXYZ')
        mr = nt.nodes.new('ShaderNodeMapRange')
        mr.inputs['From Min'].default_value = -0.2
        mr.inputs['From Max'].default_value = 0.8
        mr.inputs['To Min'].default_value = 0.03 * reflect
        mr.inputs['To Max'].default_value = reflect
        sky = nt.nodes.new('ShaderNodeBackground')
        sky.name = 'REFLECT'
        sky.inputs['Color'].default_value = (0.92, 0.94, 1.0, 1.0)
        mix = nt.nodes.new('ShaderNodeMixShader')
        nt.links.new(tc.outputs['Generated'], sep.inputs[0])
        nt.links.new(sep.outputs['Z'], mr.inputs['Value'])
        nt.links.new(mr.outputs['Result'], sky.inputs['Strength'])
        nt.links.new(lp.outputs['Is Glossy Ray'], mix.inputs['Fac'])
        nt.links.new(bg.outputs[0], mix.inputs[1])
        nt.links.new(sky.outputs[0], mix.inputs[2])
        nt.links.new(mix.outputs[0], out.inputs['Surface'])
    if not fog or len(fog) < 11:
        box = S.sc.objects.get('KilnFog')     # of an earlier edit
        if box is not None:
            bpy.data.objects.remove(box, do_unlink=True)
    if fog:
        # Kiln `world fog=`: a uniform Principled Volume, in a cube for fog_min/fog_max (Blender's usual god-ray
        # setup: a world volume would absorb all sun and sky light), else on the world's Volume output
        if len(fog) >= 11:
            lo, hi = fog[5:8], fog[8:11]
            ob = S.sc.objects.get('KilnFog')
            if ob is None:
                me = bpy.data.meshes.new('KilnFog')
                me.from_pydata([(x, y, z) for z in (0, 1) for y in (0, 1) for x in (0, 1)], [],
                               [(0, 2, 3, 1), (4, 5, 7, 6), (0, 1, 5, 4), (2, 6, 7, 3), (0, 4, 6, 2), (1, 3, 7, 5)])
                ob = bpy.data.objects.new('KilnFog', me)
                S.sc.collection.objects.link(ob)
                fm = bpy.data.materials.new('KilnFog')
                fm.use_nodes = True
                fm.node_tree.nodes.clear()
                fo = fm.node_tree.nodes.new('ShaderNodeOutputMaterial')
                fv = fm.node_tree.nodes.new('ShaderNodeVolumePrincipled')
                fv.name = 'FOG'
                fm.node_tree.links.new(fv.outputs['Volume'], fo.inputs['Volume'])
                me.materials.append(fm)
            # 1 mm larger: with a floor exactly in a face of the box Cycles takes the light that leaves the floor for
            # light outside the fog (twice too bright)
            ob.location = tuple(l - 1e-3 for l in lo)
            ob.scale = tuple(h - l + 2e-3 for l, h in zip(lo, hi))
            vol = ob.data.materials[0].node_tree.nodes['FOG']
        else:
            out = next(n for n in nt.nodes if n.type == 'OUTPUT_WORLD')
            vol = nt.nodes.new('ShaderNodeVolumePrincipled')
            vol.name = 'FOG'
            nt.links.new(vol.outputs['Volume'], out.inputs['Volume'])
        _fog_density(ob.data.materials[0].node_tree if len(fog) >= 11 else nt, vol, fog[0], more.get('noise'),
                     more.get('height', 0.0), more.get('base', 0.0))
        vol.inputs['Color'].default_value = (fog[1], fog[2], fog[3], 1.0)
        vol.inputs['Anisotropy'].default_value = fog[4]
    A('world: %s strength %g%s%s' % (os.path.basename(hdri) if hdri else 'colour', strength,
                                     ' reflect %g' % reflect if reflect > 0 and not hdri else '',
                                     ' fog %g' % fog[0] if fog else ''))


def _enum_match(obj, k, v):
    """Blender enum item whose identifier or name matches v ignoring case, spaces, '_' and '-'."""
    try:
        items = obj.bl_rna.properties[k].enum_items
    except (KeyError, AttributeError):
        return None
    key = lambda s: ''.join(ch for ch in str(s).lower() if ch.isalnum())
    want = key(v)
    for it in items:
        if key(it.identifier) == want or key(it.name) == want:
            return it.identifier
    return None


def _setp(obj, k, v, tag):
    try:
        setattr(obj, k, v)
    except Exception as e:
        alt = _enum_match(obj, k, v) if isinstance(v, str) else None
        if alt is not None:
            try:
                setattr(obj, k, alt)
                return
            except Exception:
                pass
        W('%s.%s=%r: %s' % (tag, k, v, e))


def render(d):
    sc = S.sc
    r = sc.render
    r.resolution_x, r.resolution_y = d['res']
    r.resolution_percentage = d['pct']
    r.film_transparent = d['transparent']
    vs = sc.view_settings
    _setp(sc.display_settings, 'display_device', 'sRGB', 'display')
    _setp(vs, 'view_transform', d['view'], 'view')
    _setp(vs, 'look', d['look'], 'view')
    vs.exposure = d['exposure']
    vs.gamma = d['gamma']
    for k, v in (d.get('eevee') or {}).items():
        if hasattr(sc.eevee, k):
            _setp(sc.eevee, k, v, 'eevee')
    sc.eevee.taa_render_samples = d['spp']
    for k, v in (d.get('cycles') or {}).items():
        _setp(sc.cycles, k, v, 'cycles')
    for k, v in (d.get('view_extra') or {}).items():
        if k not in ('view_transform', 'look', 'exposure', 'gamma'):
            _setp(vs, k, v, 'view')
    # `render shutter=`: Blender's own motion blur, centred on the frame (its default position)
    shutter = d.get('shutter') or 0.0
    r.use_motion_blur = shutter > 0.0
    if shutter > 0.0:
        r.motion_blur_shutter = shutter
        r.motion_blur_position = 'CENTER'
    for k, v in (d.get('render_extra') or {}).items():
        if hasattr(r, k):
            _setp(r, k, v, 'render')
    im = r.image_settings
    im.file_format, im.color_mode, im.color_depth, im.compression = 'PNG', 'RGB', '8', 15
    A('render %dx%d %d%% %s look=%s ev=%g spp=%d' % (d['res'][0], d['res'][1], d['pct'], d['view'], d['look'], d['exposure'], d['spp']))


def compositor(comp):
    """Compositor graph (Phase 0 extras format): nodes [{name,type,inputs}], links [[a,out,b,in]]."""
    sc = S.sc
    ng = bpy.data.node_groups.new(comp.get('node_group', 'Compositor'), 'CompositorNodeTree')
    nodes = {}
    for nd in comp['nodes']:
        n = ng.nodes.new(nd['type'])
        n.name = nd['name']
        nodes[nd['name']] = n
        if nd['type'] == 'NodeGroupOutput':
            ng.interface.new_socket('Image', in_out='OUTPUT', socket_type='NodeSocketColor')
        for k, v in (nd.get('inputs') or {}).items():
            s = n.inputs.get(k)
            if s is None or not hasattr(s, 'default_value'):
                continue
            try:
                s.default_value = v
            except Exception as e:
                W('compositor %s.%s=%r: %s' % (nd['name'], k, v, e))
    for fn, fs, tn, ts in comp.get('links', []):
        try:
            ng.links.new(nodes[fn].outputs[fs], nodes[tn].inputs[ts])
        except Exception as e:
            W('compositor link %s.%s->%s.%s: %s' % (fn, fs, tn, ts, e))
    sc.compositing_node_group = ng
    sc.render.use_compositing = True
    A('compositor: ' + ', '.join(n['type'] for n in comp['nodes']))


def _sock(coll, ident):
    for s in coll:
        if s.identifier == ident:
            return s
    for s in coll:
        if s.name == ident:
            return s
    raise KeyError(ident)


# a picture layer of `render layers=` / `comp in=`: Blender's passes that hold it, and the socket `comp` reads
PASSES = {
    'depth': (('z',), 'Depth'),
    'normal': (('normal',), 'Normal'),
    'color': (('diffuse_color',), 'Diffuse Color'),
    'glow': (('emit',), 'Emission'),
    'sky': (('environment',), 'Environment'),
    'light': (('diffuse_direct', 'diffuse_indirect', 'glossy_direct', 'glossy_indirect'), None),
    'shadow': (('shadow',), 'Shadow'),
    'object': (('cryptomatte_object', 'cryptomatte_asset'), None),
    'material': (('cryptomatte_material',), None),
    'motion': (('vector',), 'Vector'),
}


def passes(names):
    """Switch on the passes of these layers. A pass the engine does not have is left out."""
    for vl in S.sc.view_layers:
        for n in names:
            for p in PASSES.get({'mask': 'object', 'mat': 'material'}.get(n.split(':')[0], n), ((),))[0]:
                if hasattr(vl, 'use_pass_' + p):
                    setattr(vl, 'use_pass_' + p, True)


def _layer(ng, rl, name):
    """The socket of a picture layer in the compositor tree `ng`."""
    kind, _, of = name.partition(':')
    if not of:
        o = rl.outputs.get(PASSES[name][1])
        if o is None or not o.enabled:
            raise RuntimeError('comp: this engine has no %s pass' % name)
        return o
    n = ng.nodes.new('CompositorNodeCryptomatteV2')
    n.source, n.scene = 'RENDER', S.sc
    n.layer_name = '%s.%s' % (S.sc.view_layers[0].name, 'CryptoObject' if kind == 'mask' else 'CryptoMaterial')
    o = S.objs.get(of) if kind == 'mask' else None
    # a material made here is called `kiln:<name>` in Blender
    n.matte_id = ','.join(x.name for x in [o, *o.children_recursive]) if o is not None else S.mats.get(of, of)
    return n.outputs['Matte']


def comp_graph(spec):
    """kiln `comp` lines (kiln-bridge comp::spec, the kiln-comp parity format) on the Render Layers image."""
    sc = S.sc
    ng = bpy.data.node_groups.new('Compositor', 'CompositorNodeTree')
    ng.interface.new_socket('Image', in_out='OUTPUT', socket_type='NodeSocketColor')
    used = sorted({v[6:] for nd in spec['nodes'] for v in nd[3].values() if isinstance(v, str) and v.startswith('layer:')})
    passes(used)
    rl = ng.nodes.new('CompositorNodeRLayers')
    out = ng.nodes.new('NodeGroupOutput')
    layers = {n: _layer(ng, rl, n) for n in used}
    nodes = []
    for t, ins, props, links in spec['nodes']:
        n = ng.nodes.new(t)
        for k, v in props.items():
            if k in ('curves', 'tone', 'extend'):
                continue
            try:
                setattr(n, k, v)
            except Exception as e:
                W('comp %s.%s=%r: %s' % (t, k, v, e))
        if 'curves' in props:
            m = n.mapping
            if 'tone' in props:
                m.tone = props['tone']
            if 'extend' in props:
                m.extend = props['extend']
            for ci, pts in props['curves'].items():
                cv = m.curves[int(ci)]
                while len(cv.points) > 2:
                    cv.points.remove(cv.points[-1])
                cv.points[0].location = pts[0]
                cv.points[1].location = pts[-1]
                for p in pts[1:-1]:
                    cv.points.new(*p)
            m.update()
        for k, v in ins.items():
            try:
                _sock(n.inputs, k).default_value = tuple(v) if isinstance(v, list) else v
            except Exception as e:
                W('comp %s.%s=%r: %s' % (t, k, v, e))
        for k, src in links.items():
            if isinstance(src, str):
                o = rl.outputs['Image'] if src == 'render' else layers[src[6:]]
            else:
                o = _sock(nodes[src[0]].outputs, src[1])
            ng.links.new(o, _sock(n.inputs, k))
        nodes.append(n)
    last = _sock(nodes[-1].outputs, spec['out']) if nodes else rl.outputs['Image']
    ng.links.new(last, out.inputs[0])
    sc.compositing_node_group = ng
    sc.render.use_compositing = True
    S.flares = [dict(f, tree=ng, at_node=nodes[f['at_node']], light_node=nodes[f['light_node']]) for f in spec.get('flares', [])]
    A('comp: %d nodes' % len(nodes))


def _flare_light(sc, f):
    if f['light'] is not None:
        o = S.objs.get(f['light'])
        return o if o is not None and o.type == 'LIGHT' else None
    return next((o for o in sc.objects if o.type == 'LIGHT' and o.data.type == 'SUN'), None)


def _flare_now(sc, light):
    """Where `light` is in the frame (fractions, y up), how much of it the camera sees, and its colour (kiln-render flare.rs)."""
    from bpy_extras.object_utils import world_to_camera_view
    dg = bpy.context.evaluated_depsgraph_get()
    cam = sc.camera.evaluated_get(dg)
    m = light.evaluated_get(dg).matrix_world
    o = cam.matrix_world.translation
    if light.data.type == 'SUN':
        d, dist = (m.to_3x3() @ Vector((0, 0, 1))).normalized(), 1e9
    else:
        d = m.translation - o
        dist = d.length
        d.normalize()
    x, y, z = world_to_camera_view(sc, cam, o + d)
    c = [v / max(max(light.data.color), 1e-6) for v in light.data.color]
    if z <= 1e-3 or cam.data.type != 'PERSP':
        return 0.5, 0.5, 0.0, c
    u = min(max((max(abs(2 * x - 1), abs(2 * y - 1)) - 1) / 0.15, 0), 1)
    seen = 1 - u * u * (3 - 2 * u)
    if seen > 0:
        a = d.orthogonal().normalized()
        b = d.cross(a)
        k, n = math.tan(math.radians(0.75)), 12
        free = 0
        for i in range(n * n):
            p, q = (2 * (i % n + 0.5) / n - 1) * k, (2 * (i // n + 0.5) / n - 1) * k
            free += not sc.ray_cast(dg, o, (d + a * p + b * q).normalized(), distance=dist * 0.99)[0]
        seen *= free / (n * n)
    return x, y, seen, c


def _flare_keys(sc):
    """Key every lens flare's light on each frame: the compositor tree cannot read the scene."""
    fl = S.flares
    if not fl:
        return
    w, h = sc.render.resolution_x, sc.render.resolution_y
    now = sc.frame_current
    for f in fl:
        light = _flare_light(sc, f)
        if f['at'] is None and (light is None or sc.camera is None):
            W('comp flare: no light%s' % ('' if f['light'] is None else ' %s' % f['light']))
            continue
        for fr in [now] if f['at'] is not None else range(sc.frame_start, sc.frame_end + 1):
            if f['at'] is not None:
                x, y, seen, c = f['at'][0], f['at'][1], 1.0, (1, 1, 1)
            else:
                sc.frame_set(fr)
                x, y, seen, c = _flare_now(sc, light)
            at = ((2 * x - 1) * w / max(w, h), (2 * y - 1) * h / max(w, h))
            for node, vs in ((f['at_node'], at), (f['light_node'], [seen * g * v for g, v in zip(f['gain'], c)])):
                for i, v in enumerate(vs):
                    node.inputs[i].default_value = v
                    if f['at'] is None:
                        node.inputs[i].keyframe_insert('default_value', frame=fr)
    sc.frame_set(now)


_LA_POINTERS = {'target_layer', 'target_material', 'source_object', 'source_collection', 'source_camera', 'light_contour_object'}


def lineart(la):
    """Grease Pencil Line Art object (as the Phase 0 bridge built it)."""
    sc = S.sc
    name = la.get('object', 'LineArt')
    gp = bpy.data.grease_pencils.new(name)
    layer = la.get('target_layer') or 'Lines'
    gp.layers.new(layer)
    gpo = _link(bpy.data.objects.new(name, gp))
    gm = bpy.data.materials.new(la.get('target_material') or 'lineart_material')
    bpy.data.materials.create_gpencil_data(gm)
    gm.grease_pencil.color = la['gp_material']['color']
    gp.materials.append(gm)
    md = gpo.modifiers.new('lineart', 'LINEART')
    md.target_layer = layer
    md.target_material = gm
    n_ok, bad = 0, []
    for k, v in la.items():
        if k in _LA_POINTERS or k in ('object', 'gp_material', 'type', 'name') or not hasattr(md, k):
            continue
        try:
            if getattr(md.bl_rna.properties[k], 'is_readonly', False):
                continue
            cur = getattr(md, k)
            if hasattr(cur, '__len__') and not isinstance(cur, str) and isinstance(v, list):
                setattr(md, k, v)
            elif isinstance(v, (bool, int, float, str)):
                setattr(md, k, v)
            else:
                continue
            n_ok += 1
        except Exception:
            bad.append(k)
    for k in ('source_object', 'source_collection', 'source_camera', 'light_contour_object'):
        if la.get(k):
            ref = S.objs.get(la[k]) if 'collection' not in k else bpy.data.collections.get(la[k])
            if ref is not None:
                setattr(md, k, ref)
            else:
                W('line art %s=%s not found' % (k, la[k]))
    S.objs[name] = gpo
    A('line art %s: %d props%s' % (name, n_ok, (' (skipped %s)' % bad) if bad else ''))


def extras(target, path, d):
    """Blender-only passthrough: setattr(target.<path>, k, v) for each item (target = IR object name, or '' = scene)."""
    base = S.sc if not target else S.objs.get(target)
    if base is None:
        W('extras: %s missing' % target)
        return
    obj = base.path_resolve(path) if path else base
    for k, v in d.items():
        _setp(obj, k, v, 'extras %s.%s' % (target or 'scene', path))


def flat_extras(target, d):
    """Flat `x={"attr": v}` on an object: set the items the Blender object has (`visible_shadow`,
    `hide_select`, ...); other keys stay IR data. Logs what reached Blender."""
    o = S.objs.get(target)
    if o is None:
        return
    done = []
    for k, v in d.items():
        rp = o.bl_rna.properties.get(k)
        if k != 'bpy' and rp is not None and not rp.is_readonly:
            _setp(o, k, v, 'x %s' % target)
            done.append(k)
    if done:
        A('x %s: %s set on the Blender object' % (target, ','.join(done)))


def rays(name, shadow, camera, catcher=False, holdout=False):
    """Ray visibility of an IR object: casts shadows / seen by the camera / shows only shadows / cuts a hole."""
    o = S.objs.get(name)
    if o is None:
        W('rays: %s missing' % name)
        return
    for o in (o, *(h for h, _ in S.fur.get(name, ()))):
        o.visible_shadow = bool(shadow)
        o.visible_camera = bool(camera)
        o.is_shadow_catcher, o.is_holdout = bool(catcher), bool(holdout)


def light_only(name, objs):
    """Light linking: the light shines on `objs` alone; None = on everything."""
    o = S.objs.get(name)
    if o is None:
        W('light_only: %s missing' % name)
        return
    c = o.light_linking.receiver_collection
    if objs is None:
        o.light_linking.receiver_collection = None
        if c is not None:
            bpy.data.collections.remove(c)
        return
    if c is None:
        c = bpy.data.collections.new('only:' + name)
        o.light_linking.receiver_collection = c
    for x in list(c.objects):
        c.objects.unlink(x)
    for n in objs:
        for x in (S.objs.get(n), *(h for h, _ in S.fur.get(n, ()))):
            if x is not None and x.name not in c.objects:
                c.objects.link(x)


# ---------------------------------------------------------------- rendering

def setup_engine(engine, spp, denoise=True):
    sc = S.sc
    info = {}
    if engine == 'eevee':
        sc.render.engine = 'BLENDER_EEVEE'
        sc.eevee.taa_render_samples = spp
    elif engine == 'workbench':
        sc.render.engine = 'BLENDER_WORKBENCH'
    else:
        sc.render.engine = 'CYCLES'
        prefs = bpy.context.preferences.addons['cycles'].preferences
        info['devices'] = []
        for kind in ('OPTIX', 'METAL', 'HIP', 'ONEAPI'):
            try:
                prefs.compute_device_type = kind
            except TypeError:  # not in this build of Blender (METAL is Mac only, the others are not on Mac)
                continue
            prefs.get_devices()
            for d in prefs.devices:
                d.use = (d.type == kind)
            info['devices'] = ['%s (%s)' % (d.name, d.type) for d in prefs.devices if d.use]
            if info['devices']:
                break
        if not info['devices']:
            raise RuntimeError('no GPU for Cycles (OptiX, Metal, HIP, oneAPI): refusing CPU render')
        c = sc.cycles
        c.device = 'GPU'
        c.samples = spp
        c.use_denoising = denoise
        c.denoiser = 'OPENIMAGEDENOISE'
        c.denoising_use_gpu = True
    return info


def _save_layers(p):
    """The passes of the frame just rendered, as one multilayer EXR."""
    im = S.sc.render.image_settings
    keep = [(k, getattr(im, k)) for k in ('media_type', 'file_format', 'color_mode', 'color_depth', 'compression') if hasattr(im, k)]
    try:
        if hasattr(im, 'media_type'):
            im.media_type = 'MULTI_LAYER_IMAGE'
        im.file_format, im.color_depth, im.exr_codec = 'OPEN_EXR_MULTILAYER', '16', 'ZIP'
        bpy.data.images['Render Result'].save_render(p, scene=S.sc)
    finally:
        for k, v in keep:
            setattr(im, k, v)


def render_frames(engine, spp, frames, out, pattern='frame_%04d.png', layers=()):
    sc = S.sc
    info = setup_engine(engine, spp)
    passes(layers)
    # several frames: keep Cycles' scene data on the GPU between them (~0.45 s a 1080p frame)
    sc.render.use_persistent_data = engine == 'cycles' and len(frames) > 1
    os.makedirs(out, exist_ok=True)
    ms, files = [], []
    for f in frames:
        sc.frame_set(f)
        p = os.path.join(out, pattern % f)
        sc.render.filepath = p
        t = time.perf_counter()
        bpy.ops.render.render(write_still=True, scene=sc.name)
        if layers:
            _save_layers(os.path.splitext(p)[0] + '.exr')
        ms.append(round((time.perf_counter() - t) * 1000, 1))
        files.append(p)
    if engine != 'cycles':
        try:
            import gpu
            info['gpu'] = '%s (%s)' % (gpu.platform.renderer_get(), gpu.platform.backend_type_get())
        except Exception as e:
            info['gpu'] = 'unavailable: %s' % e
    info.update({'frame_ms': ms, 'files': files})
    return info
