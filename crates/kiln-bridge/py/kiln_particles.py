# SPDX-License-Identifier: GPL-3.0-or-later
# Baked particles in Blender. Run inside kiln_rt's namespace (kiln-bridge/src/particles.rs sends it once per scene that
# has particles). Rust works out every frame's quads and mesh copies for the camera Blender reports; this fills them in
# on each frame change and makes the materials read their colour, opacity and glow.
import numpy as np

PARTICLES = {'frames': {}, 'mats': set()}


def particle_views(frames):
    """Camera place, right, up and looking direction (and 1 for a parallel projection) at each frame."""
    out = []
    for f in frames:
        S.sc.frame_set(f)
        c = S.sc.camera
        m = c.matrix_world if c else Matrix.Identity(4)
        r = m.to_3x3().normalized()
        out.append([list(m.translation), list(r.col[0]), list(r.col[1]), list(-r.col[2]),
                    1 if c and c.data.type == 'ORTHO' else 0])
    return out


def _node_in(nt, node, name, make):
    """Replace input `name` of `node` by make(what fed it: a socket, or None and its value)."""
    s = node.inputs[name]
    src = s.links[0].from_socket if s.is_linked else None
    v = s.default_value
    v = tuple(v) if hasattr(v, '__len__') else v
    nt.links.new(make(src, v), s)


def _math(nt, op, a, b=None, clamp=False):
    n = nt.nodes.new('ShaderNodeMath')
    n.operation, n.use_clamp = op, clamp
    for i, x in enumerate((a, b)):
        if x is None:
            continue
        if isinstance(x, (int, float)):
            n.inputs[i].default_value = x
        else:
            nt.links.new(x, n.inputs[i])
    return n.outputs[0]


def _mix(nt, op, a, b):
    n = nt.nodes.new('ShaderNodeMix')
    n.data_type, n.blend_type, n.clamp_result = 'RGBA', op, False
    n.inputs[0].default_value = 1.0
    for i, x in ((6, a), (7, b)):
        if isinstance(x, tuple):
            n.inputs[i].default_value = x if len(x) == 4 else (*x, 1.0)
        else:
            nt.links.new(x, n.inputs[i])
    return n.outputs[2]


def _particle_mat(m, copies, round_, soft):
    """Colour x the particle's, alpha x its opacity (and the round falloff), emission x colour + colour x glow."""
    if m is None or m.name in PARTICLES['mats']:
        return
    PARTICLES['mats'].add(m.name)
    nt = m.node_tree
    kind = 'INSTANCER' if copies else 'GEOMETRY'

    def attr(name):
        n = nt.nodes.new('ShaderNodeAttribute')
        n.attribute_type, n.attribute_name = kind, name
        return n
    rgb = attr('kiln_rgb').outputs['Vector']
    look = nt.nodes.new('ShaderNodeSeparateXYZ')
    nt.links.new(attr('kiln_look').outputs['Vector'], look.inputs[0])
    opacity, glow = look.outputs[0], look.outputs[1]
    if round_:
        uv = nt.nodes.new('ShaderNodeSeparateXYZ')
        nt.links.new(attr('UVMap').outputs['Vector'], uv.inputs[0])
        d = [_math(nt, 'MULTIPLY_ADD', uv.outputs[i], 2.0) for i in (0, 1)]
        for x in d:
            x.node.inputs[2].default_value = -1.0
        r = _math(nt, 'SQRT', _math(nt, 'ADD', _math(nt, 'MULTIPLY', d[0], d[0]), _math(nt, 'MULTIPLY', d[1], d[1])))
        t = _math(nt, 'SUBTRACT', 1.0, r, True)
        w = _math(nt, 'MULTIPLY', _math(nt, 'MULTIPLY', t, t), _math(nt, 'SUBTRACT', 3.0, _math(nt, 'MULTIPLY', t, 2.0)))
        opacity = _math(nt, 'MULTIPLY', opacity, w)
    for b in [n for n in nt.nodes if n.type == 'BSDF_PRINCIPLED']:
        _node_in(nt, b, 'Base Color', lambda s, v: _mix(nt, 'MULTIPLY', s or v, rgb))
        _node_in(nt, b, 'Alpha', lambda s, v: _math(nt, 'MULTIPLY', s or v, opacity))
        # emission: colour x strength x tint + tint x glow, strength 1
        st = b.inputs['Emission Strength']
        k = st.links[0].from_socket if st.is_linked else st.default_value

        def scaled(c, f):
            n = nt.nodes.new('ShaderNodeVectorMath')
            n.operation = 'SCALE'
            if isinstance(c, tuple):
                n.inputs[0].default_value = c[:3]
            else:
                nt.links.new(c, n.inputs[0])
            if isinstance(f, (int, float)):
                n.inputs['Scale'].default_value = f
            else:
                nt.links.new(f, n.inputs['Scale'])
            return n.outputs[0]
        _node_in(nt, b, 'Emission Color', lambda s, v: _mix(
            nt, 'ADD', _mix(nt, 'MULTIPLY', scaled(s or v, k), rgb), scaled(rgb, glow)))
        for x in list(st.links):
            nt.links.remove(x)
        st.default_value = 1.0
        if soft:
            # half of the light passes through
            tl = nt.nodes.new('ShaderNodeBsdfTranslucent')
            nt.links.new(b.inputs['Base Color'].links[0].from_socket, tl.inputs['Color'])
            df = nt.nodes.new('ShaderNodeBsdfDiffuse')
            nt.links.new(b.inputs['Base Color'].links[0].from_socket, df.inputs['Color'])
            em = nt.nodes.new('ShaderNodeEmission')
            nt.links.new(b.inputs['Emission Color'].links[0].from_socket, em.inputs['Color'])
            half = nt.nodes.new('ShaderNodeMixShader')
            half.inputs[0].default_value = 0.5
            nt.links.new(df.outputs[0], half.inputs[1])
            nt.links.new(tl.outputs[0], half.inputs[2])
            add = nt.nodes.new('ShaderNodeAddShader')
            nt.links.new(half.outputs[0], add.inputs[0])
            nt.links.new(em.outputs[0], add.inputs[1])
            clear = nt.nodes.new('ShaderNodeBsdfTransparent')
            mix = nt.nodes.new('ShaderNodeMixShader')
            nt.links.new(b.inputs['Alpha'].links[0].from_socket, mix.inputs[0])
            nt.links.new(clear.outputs[0], mix.inputs[1])
            nt.links.new(add.outputs[0], mix.inputs[2])
            for x in list(b.outputs[0].links):
                nt.links.new(mix.outputs[0], x.to_socket)


def _attr(me, name, kind, data):
    a = me.attributes.get(name) or me.attributes.new(name, kind, 'POINT')
    a.data.foreach_set({'FLOAT_VECTOR': 'vector', 'FLOAT4X4': 'value'}[kind], data)


def _quads(d, raw):
    o = S.objs.get(d['host'])
    if o is None:
        return
    n = d['n']
    pos, nrm, uv, rgb, look = np.split(raw, np.cumsum([12 * n, 12 * n, 8 * n, 12 * n]))
    old = o.data
    me = bpy.data.meshes.new(old.name)
    for m in old.materials:
        me.materials.append(m)
        _particle_mat(m, False, d['round'], d['soft'])
        # point lights carry the glow
        o.visible_diffuse = not d.get('lit')
        if m is not None:
            m.use_transparency_overlap = True
    if n:
        me.vertices.add(4 * n)
        me.vertices.foreach_set('co', pos)
        me.loops.add(4 * n)
        me.loops.foreach_set('vertex_index', np.arange(4 * n, dtype=np.int32))
        me.polygons.add(n)
        me.polygons.foreach_set('loop_start', np.arange(0, 4 * n, 4, dtype=np.int32))
        me.uv_layers.new(name='UVMap').uv.foreach_set('vector', uv)
        _attr(me, 'kiln_rgb', 'FLOAT_VECTOR', rgb)
        _attr(me, 'kiln_look', 'FLOAT_VECTOR', np.column_stack(
            [look.reshape(-1, 2), np.zeros(4 * n, np.float32)]).ravel())
        if any(m and any(x.type == 'VERTEX_COLOR' for x in m.node_tree.nodes) for m in me.materials):
            _colors(me, np.ones((4 * n, 4), '<f4'))   # `mat vcol=true`: a missing attribute is black, white in Kiln
        me.update()
        me.normals_split_custom_set_from_vertices(nrm.reshape(-1, 3))
    o.data = me
    if old.users == 0:
        bpy.data.meshes.remove(old)


def _copies_tree(proto):
    """Points with a matrix -> instances of `proto`."""
    t = bpy.data.node_groups.new('kiln copies ' + proto.name, 'GeometryNodeTree')
    t.interface.new_socket('Geometry', in_out='INPUT', socket_type='NodeSocketGeometry')
    t.interface.new_socket('Geometry', in_out='OUTPUT', socket_type='NodeSocketGeometry')
    N, L = t.nodes, t.links
    i, o = N.new('NodeGroupInput'), N.new('NodeGroupOutput')
    info = N.new('GeometryNodeObjectInfo')
    info.transform_space = 'ORIGINAL'
    info.inputs['Object'].default_value = proto
    info.inputs['As Instance'].default_value = True
    at = N.new('GeometryNodeInstanceOnPoints')
    m = N.new('GeometryNodeInputNamedAttribute')
    m.data_type = 'FLOAT4X4'
    m.inputs['Name'].default_value = 'kiln_mat'
    put = N.new('GeometryNodeSetInstanceTransform')
    L.new(i.outputs[0], at.inputs['Points'])
    L.new(info.outputs['Geometry'], at.inputs['Instance'])
    L.new(at.outputs[0], put.inputs['Instances'])
    L.new(next(s for s in m.outputs if s.enabled and s.name == 'Attribute'), put.inputs['Transform'])
    L.new(put.outputs[0], o.inputs[0])
    return t


def _copies(d, raw):
    proto = S.objs.get(d['host'])
    if proto is None:
        return
    name = d['host'] + '.copies'
    o = bpy.data.objects.get(name)
    if o is None:
        # its own mesh and materials: the original keeps its colours
        proto.data = proto.data.copy()
        for k, m in enumerate(proto.data.materials):
            if m is not None:
                proto.data.materials[k] = c = m.copy()
                _particle_mat(c, True, False, d['soft'])
        for s in proto.material_slots:
            if s.link == 'OBJECT' and s.material is not None:
                s.material = c = s.material.copy()
                _particle_mat(c, True, False, d['soft'])
        o = bpy.data.objects.new(name, bpy.data.meshes.new(name))
        S.sc.collection.objects.link(o)
        for k in ('visible_shadow', 'visible_camera'):
            setattr(o, k, getattr(proto, k))
        o.modifiers.new('kiln', 'NODES').node_group = _copies_tree(proto)
        proto.hide_render = proto.hide_viewport = True
    n = d['n']
    mat, rgb, look = np.split(raw, np.cumsum([16 * n, 3 * n]))
    old = o.data
    me = bpy.data.meshes.new(name)
    if n:
        me.vertices.add(n)
        _attr(me, 'kiln_mat', 'FLOAT4X4', mat)
        _attr(me, 'kiln_rgb', 'FLOAT_VECTOR', rgb)
        _attr(me, 'kiln_look', 'FLOAT_VECTOR', np.column_stack(
            [look.reshape(-1, 2), np.zeros(n, np.float32)]).ravel())
    o.data = me
    bpy.data.meshes.remove(old)


def _smoke(d, raw):
    """`draw=fog`: the grid of densities as a volume object with a Principled Volume."""
    import os
    import openvdb
    src = S.objs.get(d['host'])
    if src is None:
        return
    name = d['host'] + '.fog'
    o = bpy.data.objects.get(name)
    if o is None:
        o = bpy.data.objects.new(name, bpy.data.volumes.new(name))
        S.sc.collection.objects.link(o)
        m = bpy.data.materials.new('kiln:' + name)
        m.use_nodes = True
        m.node_tree.nodes.clear()
        o.data.materials.append(m)
        src.hide_render = src.hide_viewport = True
    n = d['dims']
    o.hide_render = not n[0]
    if not n[0]:
        return
    g = openvdb.FloatGrid()
    g.copyFromArray(np.ascontiguousarray(raw.reshape(n[2], n[1], n[0]).transpose(2, 1, 0)))   # it ignores strides
    g.transform = openvdb.createLinearTransform(voxelSize=d['cell'])
    # OpenVDB's cells lie around whole numbers
    g.transform.postTranslate([v + 0.5 * d['cell'] for v in d['lo']])
    g.name, g.gridClass = 'density', openvdb.GridClass.FOG_VOLUME
    path = os.path.splitext(d['file'])[0] + '.vdb'
    openvdb.write(path, grids=[g])
    o.data.filepath = path
    o.data.grids.load()
    PARTICLES.setdefault('vdb', []).append(path)
    for old in PARTICLES['vdb'][:-8]:
        if os.path.exists(old):
            os.remove(old)
    del PARTICLES['vdb'][:-8]
    nt = o.data.materials[0].node_tree
    nt.nodes.clear()
    out = nt.nodes.new('ShaderNodeOutputMaterial')
    vol = nt.nodes.new('ShaderNodeVolumePrincipled')
    vol.inputs['Color'].default_value = (*d['color'], 1.0)
    vol.inputs['Anisotropy'].default_value = d['aniso']
    nt.links.new(vol.outputs['Volume'], out.inputs['Volume'])
    _fog_density(nt, vol, d['density'], d['noise'])


def _particles_now(scene, _dg=None):
    for d in PARTICLES['frames'].get(scene.frame_current, ()):
        raw = np.fromfile(d['file'], np.float32)
        (_smoke if d.get('smoke') else _copies if d['copies'] else _quads)(d, raw)


def particle_frames(frames):
    """{frame: [what to show]}, before a render call."""
    PARTICLES['frames'] = {int(k): v for k, v in frames.items()}
    S.sc.cycles.transparent_max_bounces = max(S.sc.cycles.transparent_max_bounces, 64)


for _h in list(bpy.app.handlers.frame_change_post):
    if getattr(_h, '__name__', '') == '_particles_now':
        bpy.app.handlers.frame_change_post.remove(_h)
bpy.app.handlers.frame_change_post.append(_particles_now)
