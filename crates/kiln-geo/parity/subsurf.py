"""Blender's Subdivision Surface modifier on a few cages, as JSON for tests/subsurf.rs.

blender -b --factory-startup --python crates/kiln-geo/parity/subsurf.py -- OUT.json small|big
"""
import json
import math
import random
import sys

import bmesh
import bpy

out, size = sys.argv[sys.argv.index("--") + 1:]
cases = []


def case(name, me, creases, levels, quality=3):
    """creases: {(a, b): crease}"""
    ob = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(ob)
    if creases:
        a = me.attributes.new("crease_edge", "FLOAT", "EDGE")
        for e in me.edges:
            a.data[e.index].value = creases.get(tuple(sorted(e.vertices)), 0.0)
    uv = me.uv_layers.active
    c = {
        "name": name,
        "pos": [list(v.co) for v in me.vertices],
        "faces": [list(p.vertices) for p in me.polygons],
        "creases": [[*k, v] for k, v in creases.items()],
        "uv": [list(u.uv) for u in uv.data] if uv else [],
        "levels": [],
    }
    m = ob.modifiers.new("s", "SUBSURF")
    m.quality = quality
    c["settings"] = [m.use_limit_surface, m.boundary_smooth, m.uv_smooth, m.quality]
    for n in levels:
        m.levels = n
        ev = ob.evaluated_get(bpy.context.evaluated_depsgraph_get())
        x = ev.to_mesh()
        u = x.uv_layers.active
        c["levels"].append({
            "n": n,
            "pos": [[round(k, 7) for k in v.co] for v in x.vertices],
            "faces": len(x.polygons),
            # each corner as x y z u v
            "loops": [[round(k, 6) for k in (*x.vertices[l.vertex_index].co, *u.data[l.index].uv)]
                      for l in x.loops] if u else [],
        })
        ev.to_mesh_clear()
    cases.append(c)


def mesh(name, verts, faces):
    me = bpy.data.meshes.new(name)
    me.from_pydata(verts, [], faces)
    me.update(calc_edges=True)
    return me


def prim(op, **k):
    op(**k)
    me = bpy.context.object.data
    bpy.data.objects.remove(bpy.context.object)
    return me


def monkey():
    """Without its two doubled vertices, which kiln joins."""
    me = prim(P.primitive_monkey_add)
    b = bmesh.new()
    b.from_mesh(me)
    bmesh.ops.remove_doubles(b, verts=b.verts, dist=1e-5)
    b.to_mesh(me)
    return me


P = bpy.ops.mesh
random.seed(3)
cube = [(x, y, z) for x in (-1, 1) for y in (-1, 1) for z in (-1, 1)]
cf = [(0, 1, 3, 2), (2, 3, 7, 6), (6, 7, 5, 4), (4, 5, 1, 0), (2, 6, 4, 0), (7, 3, 1, 5)]
top = [(1, 3), (3, 7), (5, 7), (1, 5)]
w = [(i * 0.7, j * 0.7, random.uniform(-0.5, 0.5)) for j in range(4) for i in range(4)]
wf = [(j * 4 + i, j * 4 + i + 1, j * 4 + i + 5, j * 4 + i + 4) for j in range(3) for i in range(3)]
hole = [f for k, f in enumerate(wf) if k != 4]
penta = [(math.cos(k * math.tau / 5), math.sin(k * math.tau / 5), 0.1 * k) for k in range(5)]
if size == "small":
    case("cube", prim(P.primitive_cube_add), {}, [1, 2])
    case("cube_top1", mesh("a", cube, cf), {k: 1.0 for k in top}, [1, 2])
    case("cube_top05", mesh("b", cube, cf), {k: 0.5 for k in top}, [1, 2, 3])
    case("cube_all03", mesh("c", cube, cf),
         {tuple(sorted((f[k], f[k - 1]))): 0.3 for f in cf for k in range(4)}, [1, 2])
    case("cube_dart", mesh("d", cube, cf), {(1, 3): 1.0}, [1, 2])
    case("cube_mixed", mesh("e", cube, cf), {(1, 3): 1.0, (3, 7): 0.4, (5, 7): 0.7, (2, 3): 0.2}, [1, 2])
    case("sheet", mesh("f", w, wf), {}, [1, 2])
    case("sheet_hole", mesh("g", w, hole), {}, [1, 2])
    case("sheet_line", mesh("h", w, wf), {(4, 5): 1.0, (5, 6): 1.0, (6, 7): 0.5}, [1, 2])
    case("tetra", mesh("i", [(0, 0, 0), (1, 0, 0), (0, 1, 0), (0, 0, 1)],
                       [(0, 2, 1), (0, 1, 3), (1, 2, 3), (0, 3, 2)]), {}, [1, 2])
    case("pyramid5", mesh("j", [*penta, (0, 0, 1.5)],
                          [(4, 3, 2, 1, 0), *[(k, (k + 1) % 5, 5) for k in range(5)]]), {}, [1, 2])
else:
    case("suzanne", monkey(), {}, [1, 2, 3])
    for w in (0.3, 0.5, 0.8, 1.0):
        # what `crease=30,w` asks for
        me = monkey()
        b = bmesh.new()
        b.from_mesh(me)
        k = {tuple(sorted(v.index for v in e.verts)): w for e in b.edges
             if len(e.link_faces) == 2 and e.calc_face_angle() > math.radians(30)}
        case(f"suzanne_{w}", me, k, [1, 2, 3])
    case("sphere", prim(P.primitive_uv_sphere_add, segments=16, ring_count=8), {}, [1, 2, 3])
    case("ico", prim(P.primitive_ico_sphere_add, subdivisions=2), {}, [1, 2, 3])
    case("cylinder", prim(P.primitive_cylinder_add, vertices=12), {}, [1, 2, 3])
    case("torus", prim(P.primitive_torus_add, major_segments=12, minor_segments=6), {}, [1, 2, 3])
json.dump({"blender": bpy.app.version_string, "cases": cases}, open(out, "w"), separators=(",", ":"))
print("subsurf:", len(cases), "cases")
