"""Four leaves for the particle presets, made from formulas (no outside material): leaves.glb with the meshes Maple, Oak,
Birch and Willow (length 1, stem at -Y, folded along the midrib and curled), leaves.png (veins, 2 x 2 atlas, grey-white so
a material can tint it) and leaves_nor.png (vein relief). Run: blender -b --factory-startup -P make_leaves.py"""
import math
import os

import bpy
import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
PX = 512


def spikes(a, tips):
    """Radius at angle `a` (0 = towards the tip) of a leaf with pointed lobes: (angle, length, width)."""
    r = 0.13
    for at, long, wide in tips:
        d = abs((a - at + math.pi) % (2 * math.pi) - math.pi) / wide
        r = max(r, long * max(0.0, 1 - d) ** 1.1 + 0.13)
    return r


def outline(kind, n=96):
    """Points round the leaf, and the point they are star-shaped about."""
    pts = []
    for i in range(n):
        u = i / n
        a = 2 * math.pi * u
        if kind == 'Maple':
            t = math.radians
            r = spikes(a, [(0, .52, t(40)), (t(62), .44, t(38)), (-t(62), .44, t(38)), (t(118), .24, t(34)), (-t(118), .24, t(34)),
                           (t(24), .30, t(17)), (-t(24), .30, t(17)), (t(46), .28, t(15)), (-t(46), .28, t(15)), (t(84), .27, t(15)), (-t(84), .27, t(15))])
            pts.append((r * math.sin(a), 0.38 + r * math.cos(a)))
            continue
        # the others: half width along the midrib, up one side and down the other
        s = 1 - 2 * u if u < .5 else 2 * u - 1  # 1 at the tip, 0 at the base
        side = 1 if u < .5 else -1
        if kind == 'Oak':
            w = .27 * math.sin(math.pi * min(1, s * .93 + .05)) ** .7 * (0.35 + .65 * s ** .6) * (1 + .33 * math.cos(s * 2 * math.pi * 3.6 + .6))
        elif kind == 'Birch':
            w = .33 * (s ** .55) * (1 - s) ** .85 * 1.75 * (1 + .06 * abs((s * 13) % 1 - .5))
        else:
            w = .105 * math.sin(math.pi * s ** .8) ** .8
        pts.append((side * max(w, .004), s))
    return pts, (0.0, 0.38 if kind == 'Maple' else 0.42)


def veins(kind):
    """Vein segments (x0, y0, x1, y1, strength)."""
    if kind == 'Maple':
        out = []
        for a, l in ((0, .6), (62, .52), (-62, .52), (118, .3), (-118, .3)):
            a = math.radians(a)
            tip = (l * math.sin(a), .38 + l * math.cos(a))
            out.append((0, .30, tip[0], tip[1], 1))
            for k in (.35, .55, .75):
                for s in (-1, 1):
                    b, q = a + s * .75, .3 * l * (1.15 - k)
                    x, y = k * tip[0], .30 + k * (tip[1] - .30)
                    out.append((x, y, x + q * math.sin(b), y + q * math.cos(b), .55))
        return out + [(0, 0, 0, .32, 1)]
    n, l, up = {'Oak': (6, .27, .10), 'Birch': (8, .30, .16), 'Willow': (14, .10, .10)}[kind]
    out = [(0, 0, 0, .99, 1)]
    for k in range(n):
        y = .08 + .8 * k / n
        for s in (-1, 1):
            out.append((0, y, s * l, y + up, .6))
    return out


def picture(kind, seed):
    """(value 0..1, height) of one leaf, PX x PX, x -0.5..0.5, y 0..1 upwards."""
    y, x = np.mgrid[0:PX, 0:PX] / (PX - 1)
    x = x - .5
    h = np.zeros((PX, PX))
    for x0, y0, x1, y1, w in veins(kind):
        dx, dy = x1 - x0, y1 - y0
        t = np.clip(((x - x0) * dx + (y - y0) * dy) / (dx * dx + dy * dy), 0, 1)
        d = np.hypot(x - x0 - t * dx, y - y0 - t * dy)
        h = np.maximum(h, w * np.exp(-(d / (.0065 * w * (1.25 - .8 * t))) ** 2))
    rng = np.random.default_rng(seed)
    spots = np.zeros((PX, PX))
    for f in (4, 9, 21, 60):
        g = rng.random((f + 2, f + 2))
        u, v = (x + .5) * f, y * f
        i, j = v.astype(int), u.astype(int)
        a, b = v - i, u - j
        a, b = a * a * (3 - 2 * a), b * b * (3 - 2 * b)
        spots += (g[i, j] * (1 - a) * (1 - b) + g[i + 1, j] * a * (1 - b) + g[i, j + 1] * (1 - a) * b + g[i + 1, j + 1] * a * b - .5) * (4 / f) ** .5
    return np.clip(.72 + .22 * spots + .28 * h, 0, 1), h + .12 * spots


def save(name, rgb):
    im = bpy.data.images.new(name, 2 * PX, 2 * PX, alpha=False)
    im.colorspace_settings.name = 'Non-Color'
    px = np.ones((2 * PX, 2 * PX, 4), np.float32)
    px[..., :3] = rgb
    im.pixels.foreach_set(px.ravel())
    im.filepath_raw, im.file_format = os.path.join(HERE, name), 'PNG'
    im.save()


def main():
    bpy.ops.wm.read_factory_settings(use_empty=True)
    col, hgt = np.zeros((2 * PX, 2 * PX)), np.zeros((2 * PX, 2 * PX))
    for k, kind in enumerate(('Maple', 'Oak', 'Birch', 'Willow')):
        cx, cy = k % 2, k // 2
        v, h = picture(kind, k)
        col[cy * PX:(cy + 1) * PX, cx * PX:(cx + 1) * PX] = v
        hgt[cy * PX:(cy + 1) * PX, cx * PX:(cx + 1) * PX] = h
        pts, (mx, my) = outline(kind)
        n, rings = len(pts), 5
        flat = [(mx, my)] + [(mx + (x - mx) * r / rings, my + (y - my) * r / rings) for r in range(1, rings + 1) for x, y in pts]
        faces = [(0, 1 + (i + 1) % n, 1 + i) for i in range(n)]
        for r in range(rings - 1):
            a, b = 1 + r * n, 1 + (r + 1) * n
            faces += [(a + i, a + (i + 1) % n, b + (i + 1) % n, b + i) for i in range(n)]
        # the stem: a thin three-sided rod
        s0 = len(flat)
        long = {'Maple': .30, 'Oak': .10, 'Birch': .20, 'Willow': .08}[kind]

        def bend(x, y):
            return .30 * abs(x) + .10 * math.sin(3 * y + k) * (1 if y > 0 else .3) - .16 * (y - .4) ** 2 + .05 * math.sin(9 * x + 5 * y + k)
        co = [(x, y - .5, bend(x, y)) for x, y in flat]
        stem_top = .28 if kind == 'Maple' else .06
        for t in range(5):
            y = stem_top - (long + stem_top) * t / 4
            for j in range(3):
                q = 2 * math.pi * j / 3
                co.append((.009 * math.cos(q) + .02 * math.sin(4 * y), y - .5, bend(0, y) - .004 + .009 * math.sin(q)))
                flat.append((0, max(y, .01)))
        for t in range(4):
            for j in range(3):
                a, b = s0 + 3 * t + j, s0 + 3 * t + (j + 1) % 3
                faces.append((a, b, b + 3, a + 3))
        z = np.mean([c[2] for c in co[:s0]])
        co = [(x, y, w - z) for x, y, w in co]
        me = bpy.data.meshes.new(kind)
        me.from_pydata(co, [], faces)
        uv = me.uv_layers.new(name='UVMap')
        for l in me.loops:
            x, y = flat[l.vertex_index]
            uv.data[l.index].uv = ((cx + .02 + .96 * (x + .5)) / 2, (cy + .02 + .96 * y) / 2)
        me.polygons.foreach_set('use_smooth', [True] * len(me.polygons))
        me.update()
        bpy.context.scene.collection.objects.link(bpy.data.objects.new(kind, me))
        print(kind, len(me.vertices), 'vertices', sum(len(p.vertices) - 2 for p in me.polygons), 'triangles')
    save('leaves.png', np.repeat(col[..., None], 3, 2))
    gy, gx = np.gradient(hgt)
    nrm = np.dstack([-gx * 5, -gy * 5, np.ones_like(hgt)])
    save('leaves_nor.png', nrm / np.linalg.norm(nrm, axis=2, keepdims=True) * .5 + .5)
    bpy.ops.export_scene.gltf(filepath=os.path.join(HERE, 'leaves.glb'), export_format='GLB', export_materials='NONE', export_normals=True, export_yup=True)


main()
