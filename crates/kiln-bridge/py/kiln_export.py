# SPDX-License-Identifier: GPL-3.0-or-later
"""kiln_export: .blend -> scene.glb + extras.json for `kiln blender import` (Blender 5.3.1, background).

    blender -b file.blend --python kiln_export.py -- out.glb extras.json [frame]

glTF export with the stock exporter, then what glTF cannot carry goes to extras.json (ported from the Kiln
Phase 0 scene library, `_lib.collect_extras`), and two material patterns the stock exporter writes wrong are
patched into the GLB JSON:
- card: Mix Shader(Fac = image Alpha, 1 = Transparent BSDF, 2 = Emission(image Color)) -> alphaMode BLEND,
  baseColorTexture = the emissive texture (its alpha), base colour black;
- back faces hidden: Mix Shader(Fac = Geometry.Backfacing, 2 = Transparent BSDF) -> doubleSided false.
Prints one line `KILNEXPORT {json}`: drops (what Kiln does not get, with why), notes, timings.
"""
import bpy, os, sys, json, time, struct

DROPS, NOTES = [], []


def all_fcurves(a):
    fcs = list(getattr(a, "fcurves", []) or [])
    for layer in getattr(a, "layers", []):
        for strip in layer.strips:
            for cb in getattr(strip, "channelbags", []):
                fcs += list(cb.fcurves)
    return fcs


def _v(x):
    if isinstance(x, (int, float, bool, str)) or x is None:
        return x
    try:
        return [_v(y) for y in x]
    except TypeError:
        return str(x)


def rna_props(o, skip=()):
    d = {}
    for p in o.bl_rna.properties:
        k = p.identifier
        if k in ('rna_type', 'name') or k in skip or p.type in ('POINTER', 'COLLECTION'):
            continue
        try:
            d[k] = _v(getattr(o, k))
        except Exception:
            pass
    for p in o.bl_rna.properties:
        if p.type == 'POINTER':
            try:
                v = getattr(o, p.identifier)
                if isinstance(v, bpy.types.ID):
                    d[p.identifier] = v.name
            except Exception:
                pass
    return d


def mat_rows(m):
    return [list(r) for r in m]


def fcurve_summary(idb):
    ad = getattr(idb, 'animation_data', None)
    if not ad or not ad.action:
        return None
    return sorted({f'{fc.data_path}[{fc.array_index}]' for fc in all_fcurves(ad.action)})


def node_inputs(n):
    d = {}
    for i in n.inputs:
        if i.is_linked or not hasattr(i, 'default_value'):
            continue
        d[i.name] = _v(i.default_value)
    return d


# ---- material patterns ----

def src(sock):
    """(node, output socket) feeding `sock`, through reroutes; (None, None) when unlinked."""
    while sock is not None and sock.is_linked:
        l = sock.links[0]
        if l.from_node.type == 'REROUTE':
            sock = l.from_node.inputs[0]
            continue
        return l.from_node, l.from_socket
    return None, None


def surface(m):
    """Node feeding the active Material Output's Surface."""
    if not m or not m.use_nodes or not m.node_tree:
        return None
    outs = [n for n in m.node_tree.nodes if n.type == 'OUTPUT_MATERIAL']
    out = next((n for n in outs if n.is_active_output), outs[0] if outs else None)
    return src(out.inputs['Surface'])[0] if out else None


def card_image(m):
    """Image node of a card material (see module doc), or None. Reversed slots are reported."""
    mix = surface(m)
    if not mix or mix.type != 'MIX_SHADER':
        return None
    fac, fs = src(mix.inputs[0])
    a, _ = src(mix.inputs[1])
    b, _ = src(mix.inputs[2])
    if not fac or fac.type != 'TEX_IMAGE' or fs.name != 'Alpha':
        return None
    for tr, em, rev in ((a, b, False), (b, a, True)):
        if tr and em and tr.type == 'BSDF_TRANSPARENT' and em.type == 'EMISSION':
            col, _ = src(em.inputs['Color'])
            if not col or col.type != 'TEX_IMAGE' or col.image != fac.image:
                return None
            if rev:
                DROPS.append(f'material.{m.name}.card (transparent where the image is opaque: exported opaque)')
                return None
            return col
    return None


def backfacing_hides(m):
    """True when the material shows nothing on back faces: Geometry.Backfacing drives a Mix Shader whose
    second shader is a Transparent BSDF (the shorts' ink). Same effect as backface culling."""
    mix = surface(m)
    if not mix or mix.type != 'MIX_SHADER':
        return False
    fac, fs = src(mix.inputs[0])
    if not fac or fac.type != 'NEW_GEOMETRY' or fs.name != 'Backfacing':
        return False
    a, _ = src(mix.inputs[1])
    b, _ = src(mix.inputs[2])
    if b and b.type == 'BSDF_TRANSPARENT':
        return True
    if a and a.type == 'BSDF_TRANSPARENT':
        DROPS.append(f'material.{m.name}.backfacing (front faces hidden: no glTF/Kiln equivalent)')
    return False


def coord_of(img_node):
    """Texture coordinate space read by an Image Texture node: ('UV', uv map name or None for the active
    one), ('Generated', None), ('Object', object name), or ('node:<type>', None) for anything else.
    Mapping nodes are followed (the glTF exporter writes them as KHR_texture_transform)."""
    n, s = src(img_node.inputs['Vector'])
    while n is not None and n.type == 'MAPPING':
        n, s = src(n.inputs['Vector'])
    if n is None:
        return 'UV', None
    if n.type == 'UVMAP':
        return 'UV', n.uv_map or None
    if n.type == 'TEX_COORD':
        if s.name == 'Object':
            return 'Object', n.object.name if n.object else None
        return s.name, None
    return f'node:{n.type}', None


def gltf_image_name(im):
    """Name the stock exporter gives an image (file stem, as in `images[].name`)."""
    base = os.path.basename(im.filepath_raw or im.filepath or '') or im.name
    return os.path.splitext(base)[0] or im.name


def material_texcoords(sc):
    users = {}
    for o in sc.objects:
        if o.type != 'MESH' or o.hide_render:
            continue
        for slot in o.material_slots:
            if slot.material:
                users.setdefault(slot.material.name, []).append(o)
    out = []
    for m in bpy.data.materials:
        if m.name not in users or not m.use_nodes or not m.node_tree:
            continue
        for n in m.node_tree.nodes:
            if n.type != 'TEX_IMAGE' or not n.image or not n.outputs['Color'].is_linked and not n.outputs['Alpha'].is_linked:
                continue
            coord, obj = coord_of(n)
            e = {'material': m.name, 'image': gltf_image_name(n.image), 'coord': coord}
            if coord == 'UV':
                # the stock exporter writes texCoord -1 when a user mesh has no such UV map; Blender reads 0
                miss = [o.name for o in users[m.name] if not (o.data.uv_layers.get(obj) if obj else o.data.uv_layers.active)]
                if not miss:
                    continue
                e['missing_uv_on'] = miss
            if coord == 'Object':
                e['object'] = obj
            if coord == 'Generated':
                e['users'] = [{'object': o.name, 'texspace_location': _v(o.data.texspace_location),
                               'texspace_size': _v(o.data.texspace_size)} for o in users[m.name]]
            if coord.startswith('node:'):
                DROPS.append(f'material.{m.name}.{e["image"]}.texcoord ({coord} drives the image coordinates)')
            out.append(e)
    return out


# ---- extras (from the Phase 0 scene library) ----

def collect_extras(sc, ink_cull):
    E = {}
    cm = sc.view_settings
    E['color_management'] = {'display_device': sc.display_settings.display_device, 'view_transform': cm.view_transform, 'look': cm.look,
                             'exposure': cm.exposure, 'gamma': cm.gamma, 'sequencer_colorspace': sc.sequencer_colorspace_settings.name,
                             'use_curve_mapping': cm.use_curve_mapping}
    r = sc.render
    E['render'] = {'resolution': [r.resolution_x, r.resolution_y, r.resolution_percentage], 'fps': r.fps, 'frames': [sc.frame_start, sc.frame_end],
                   'film_transparent': r.film_transparent, 'use_compositing': r.use_compositing, 'engine_in_blend': r.engine,
                   'eevee': {k: _v(getattr(sc.eevee, k)) for k in ('taa_render_samples', 'use_raytracing', 'use_shadows', 'shadow_ray_count', 'shadow_step_count', 'fast_gi_ray_count', 'use_volumetric_shadows') if hasattr(sc.eevee, k)},
                   'workbench': {'light': sc.display.shading.light, 'color_type': sc.display.shading.color_type, 'studio_light': sc.display.shading.studio_light,
                                 'render_aa': sc.display.render_aa}}
    w = sc.world
    wd = None
    if w and w.use_nodes:
        nt = w.node_tree
        bg = next((n for n in nt.nodes if n.type == 'BACKGROUND'), None)
        env = next((n for n in nt.nodes if n.type == 'TEX_ENVIRONMENT' and n.image), None)
        mp = next((n for n in nt.nodes if n.type == 'MAPPING'), None)
        wd = {'strength': bg.inputs['Strength'].default_value if bg else None}
        if env:
            wd.update(type='hdri', path=os.path.normpath(bpy.path.abspath(env.image.filepath)),
                      rotation_euler_rad=_v(mp.inputs['Rotation'].default_value) if mp else [0, 0, 0],
                      mapping='Generated coords -> Mapping(rotation) -> Environment (equirectangular)')
        elif bg:
            wd.update(type='color', color=_v(bg.inputs['Color'].default_value))
    E['world'] = wd
    E['area_lights'] = []
    E['punctual_lights_blender_units'] = []
    for o in sc.objects:
        if o.type != 'LIGHT' or o.hide_render:
            continue
        L = o.data
        rec = {'name': o.name, 'type': L.type, 'power_w' if L.type != 'SUN' else 'strength_w_m2': L.energy, 'color': _v(L.color),
               'matrix_world': mat_rows(o.matrix_world), 'animated': fcurve_summary(o) or fcurve_summary(L), 'use_shadow': L.use_shadow,
               'shadow_soft_size': getattr(L, 'shadow_soft_size', None)}
        if L.type == 'AREA':
            rec.update(shape=L.shape, size=L.size, size_y=L.size_y, spread=L.spread)
            E['area_lights'].append(rec)
        else:
            if L.type == 'SUN':
                rec['angle_rad'] = L.angle
            E['punctual_lights_blender_units'].append(rec)
    cam = sc.camera
    if cam:
        c = cam.data
        E['camera'] = {'name': cam.name, 'lens_mm': c.lens, 'sensor_width': c.sensor_width, 'sensor_height': c.sensor_height,
                       'sensor_fit': c.sensor_fit, 'clip': [c.clip_start, c.clip_end],
                       'dof': {'use_dof': c.dof.use_dof, 'focus_distance': c.dof.focus_distance,
                               'focus_object': c.dof.focus_object.name if c.dof.focus_object else None,
                               'aperture_fstop': c.dof.aperture_fstop, 'aperture_blades': c.dof.aperture_blades,
                               'aperture_rotation': c.dof.aperture_rotation, 'aperture_ratio': c.dof.aperture_ratio,
                               'animated': fcurve_summary(c)}}
    comp = getattr(sc, 'compositing_node_group', None)
    if comp and r.use_compositing:
        E['compositor'] = {'node_group': comp.name, 'nodes': [{'name': n.name, 'type': n.bl_idname, 'inputs': node_inputs(n)} for n in comp.nodes],
                           'links': [[l.from_node.name, l.from_socket.name, l.to_node.name, l.to_socket.name] for l in comp.links]}
    E['outlines_inverted_hull'] = []
    E['line_art'] = []
    for o in sc.objects:
        if o.hide_render:
            continue
        if o.type == 'MESH':
            for m in o.modifiers:
                if m.type == 'SOLIDIFY' and m.use_flip_normals and m.show_render:
                    ink = o.data.materials[m.material_offset] if len(o.data.materials) > m.material_offset else None
                    E['outlines_inverted_hull'].append({'object': o.name, 'thickness': m.thickness, 'offset': m.offset, 'use_flip_normals': True,
                                                        'use_rim': m.use_rim, 'material_offset': m.material_offset,
                                                        'ink_material': ink.name if ink else None,
                                                        'ink_backface_culling': (ink.use_backface_culling or ink.name in ink_cull) if ink else None})
        if o.type == 'GREASEPENCIL':
            for m in o.modifiers:
                if m.type == 'LINEART':
                    d = rna_props(m)
                    d['object'] = o.name
                    d['gp_material'] = {'color': _v(m.target_material.grease_pencil.color)} if m.target_material else None
                    E['line_art'].append(d)
    if not E['outlines_inverted_hull']:
        del E['outlines_inverted_hull']
    if not E['line_art']:
        del E['line_art']
    return E


# ---- GLB JSON patch ----

def patch_glb(path, cards, culled):
    b = open(path, 'rb').read()
    n = struct.unpack('<I', b[12:16])[0]
    j = json.loads(b[20:20 + n])
    rest = b[20 + n:]
    done_cards, done_cull = [], []
    for m in j.get('materials', []):
        nm = m.get('name')
        if nm in cards:
            em = m.get('emissiveTexture')
            if em is None:
                DROPS.append(f'material.{nm}.card (exporter wrote no emissive texture: left opaque)')
                continue
            pbr = m.setdefault('pbrMetallicRoughness', {})
            pbr['baseColorTexture'] = dict(em)
            pbr['baseColorFactor'] = [0.0, 0.0, 0.0, 1.0]
            m['alphaMode'] = 'BLEND'
            done_cards.append(nm)
        if nm in culled:
            m['doubleSided'] = False
            done_cull.append(nm)
    js = json.dumps(j, separators=(',', ':')).encode()
    js += b' ' * (-len(js) % 4)
    total = 12 + 8 + len(js) + len(rest)
    open(path, 'wb').write(b'glTF' + struct.pack('<II', 2, total) + struct.pack('<I', len(js)) + b'JSON' + js + rest)
    return done_cards, done_cull


def main():
    argv = sys.argv[sys.argv.index('--') + 1:]
    glb, extras_path = argv[0], argv[1]
    sc = bpy.context.scene
    if len(argv) > 2 and argv[2]:
        sc.frame_set(int(argv[2]))
    t = time.perf_counter()
    used = {s.material.name for o in sc.objects if not o.hide_render for s in getattr(o, 'material_slots', []) if s.material}
    cards = {m.name for m in bpy.data.materials if m.name in used and card_image(m)}
    culled = {m.name for m in bpy.data.materials if m.name in used and backfacing_hides(m)}
    E = collect_extras(sc, culled)
    tc = material_texcoords(sc)
    if tc:
        E['material_texcoords'] = tc
    analyse_ms = (time.perf_counter() - t) * 1000
    opts = dict(export_format='GLB', export_apply=True, export_animations=False, export_cameras=True, export_lights=True,
                export_yup=True, use_renderable=True, export_image_format='AUTO')
    t = time.perf_counter()
    bpy.ops.export_scene.gltf(filepath=glb, **opts)
    export_ms = (time.perf_counter() - t) * 1000
    done_cards, done_cull = patch_glb(glb, cards, culled)
    if done_cards:
        NOTES.append(f'{len(done_cards)} card materials (Emission x Transparent by image alpha) exported with alpha blend')
    if done_cull:
        NOTES.append(f'{len(done_cull)} materials hiding back faces (Geometry.Backfacing -> Transparent) exported as back-face cull')
    json.dump(E, open(extras_path, 'w'), indent=1)
    print('KILNEXPORT ' + json.dumps({'drops': sorted(set(DROPS)), 'notes': NOTES, 'cards': done_cards, 'culled': done_cull,
                                      'analyse_ms': round(analyse_ms, 1), 'export_ms': round(export_ms, 1)}), flush=True)


main()
