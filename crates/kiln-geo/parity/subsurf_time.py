"""Time of Blender's Subdivision Surface modifier on a cube (tests/subsurf.rs, `speed`)."""
import time

import bpy

bpy.ops.mesh.primitive_cube_add()
ob = bpy.context.object
m = ob.modifiers.new("s", "SUBSURF")
for n in range(5, 11):
    m.levels = n
    best = 1e9
    for k in range(5):
        ob.data.vertices[0].co.x = -1 - k * 1e-4
        ob.data.update_tag()
        t = time.perf_counter()
        me = ob.evaluated_get(bpy.context.evaluated_depsgraph_get()).to_mesh()
        me.corner_normals[0]
        best = min(best, time.perf_counter() - t)
    print(f"cube level {n}: {len(me.polygons)} quads {best * 1000:.1f} ms")
