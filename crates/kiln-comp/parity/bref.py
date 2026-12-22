# Blender side of the kiln-comp parity harness (run with Blender's Python, headless, read-only inputs).
#   blender -b --factory-startup --python bref.py -- input <src.exr> <dir> <w> <h>
#   blender -b --factory-startup --python bref.py -- ref <dir> <in.f32> <w> <h> <case> [...]
#   blender -b --factory-startup --python bref.py -- spec <dir> <in.f32> <w> <h> <case> [...]
#   blender -b --factory-startup --python bref.py -- cmp <dir> <w> <h> <case> [...]
# Frames are raw little-endian float32 RGBA, rows top-down. Cases come from cases.py next to this file.
import bpy
import json
import math
import os
import sys
import time

import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from cases import CASES, DEBUG, SCENE_GRAPH  # noqa: E402

ALL = dict(CASES)
ALL.update(DEBUG)
ALL["scene_bloom"] = SCENE_GRAPH


def load_f32(path, w, h):
    return np.fromfile(path, dtype="<f4").reshape(h, w, 4)


def save_f32(path, a):
    a.astype("<f4").tofile(path)


def exr_to_np(path):
    img = bpy.data.images.load(path, check_existing=False)
    w, h = img.size
    a = np.empty(w * h * 4, dtype=np.float32)
    img.pixels.foreach_get(a)
    bpy.data.images.remove(img)
    return a.reshape(h, w, 4)[::-1].copy(), w, h


def make_input(src, out_dir, w, h):
    a, sw, sh = exr_to_np(src)
    fy, fx = sh // h, sw // w
    a = a[: h * fy, : w * fx].reshape(h, fy, w, fx, 4).mean(axis=(1, 3))
    yy, xx = np.mgrid[0:h, 0:w].astype(np.float32)
    rng = np.random.default_rng(7)
    # HDR highlights: blobs and a thin line, so glare has something to work on.
    for _ in range(14):
        cx, cy = rng.uniform(0.05, 0.95) * w, rng.uniform(0.05, 0.95) * h
        r = rng.uniform(1.5, 9.0)
        peak = rng.uniform(3.0, 40.0)
        col = rng.uniform(0.3, 1.0, 3)
        g = np.exp(-((xx - cx) ** 2 + (yy - cy) ** 2) / (2 * r * r)) * peak
        a[..., :3] += g[..., None] * col
    a[int(h * 0.7), int(w * 0.1): int(w * 0.6), :3] += np.array([6.0, 5.0, 3.0])
    # A colour ramp band (saturated hues and negatives are left out: renders are non-negative).
    band = (yy > h * 0.88) & (yy < h * 0.95)
    hue = xx / w
    a[..., 0] = np.where(band, np.clip(np.abs(hue * 6 - 3) - 1, 0, 1) * 1.5, a[..., 0])
    a[..., 1] = np.where(band, np.clip(2 - np.abs(hue * 6 - 2), 0, 1) * 1.5, a[..., 1])
    a[..., 2] = np.where(band, np.clip(2 - np.abs(hue * 6 - 4), 0, 1) * 1.5, a[..., 2])
    # Alpha: 1 in the middle, 0.3 at the corners.
    d = np.sqrt(((xx - w / 2) / (w / 2)) ** 2 + ((yy - h / 2) / (h / 2)) ** 2) / math.sqrt(2)
    a[..., 3] = 1.0 - 0.7 * np.clip(d, 0, 1)
    os.makedirs(out_dir, exist_ok=True)
    save_f32(os.path.join(out_dir, "in.f32"), a.astype(np.float32))
    print("input", w, h, "max", float(a[..., :3].max()), "mean", float(a[..., :3].mean()))


def set_in(sock, v):
    if isinstance(v, (tuple, list)):
        sock.default_value = tuple(v)
    else:
        sock.default_value = v


def sock(coll, ident):
    for s in coll:
        if s.identifier == ident:
            return s
    for s in coll:
        if s.name == ident:
            return s
    raise KeyError(ident)


def first_out(n):
    for ident in ("Image", "Result_Color", "Mask", "Result", "Vector", "Value"):
        for s in n.outputs:
            if s.identifier == ident:
                return s
    return n.outputs[0]


def build(scene, case, img):
    tree = bpy.data.node_groups.new("kiln_parity", "CompositorNodeTree")
    tree.interface.new_socket(name="Image", in_out="OUTPUT", socket_type="NodeSocketColor")
    src = tree.nodes.new("CompositorNodeImage")
    src.image = img
    out = tree.nodes.new("NodeGroupOutput")
    nodes = []
    for t, ins, props, links in case["nodes"]:
        n = tree.nodes.new(t)
        for k, v in props.items():
            if k in ("curves", "tone"):
                continue
            setattr(n, k, v)
        if "curves" in props:
            m = n.mapping
            if "tone" in props:
                m.tone = props["tone"]
            for ci, pts in props["curves"].items():
                cv = m.curves[ci]
                while len(cv.points) > 2:
                    cv.points.remove(cv.points[-1])
                cv.points[0].location = pts[0]
                cv.points[1].location = pts[-1]
                for p in pts[1:-1]:
                    cv.points.new(*p)
            m.update()
        for k, v in ins.items():
            set_in(sock(n.inputs, k), v)
        for k, s in links.items():
            if s == "render":
                o = src.outputs["Image"]
            elif isinstance(s, (tuple, list)):
                o = sock(nodes[s[0]].outputs, s[1])
            else:
                o = first_out(nodes[s])
            tree.links.new(o, sock(n.inputs, k))
        nodes.append(n)
    for f in case.get("flares", []):  # a flare with at=: kiln_rt's _flare_keys for a fixed place
        w, h = img.size
        (x, y), m = f["at"], max(w, h)
        for node, vs in ((f["at_node"], ((2 * x - 1) * w / m, (2 * y - 1) * h / m)), (f["light_node"], f["gain"])):
            for i, v in enumerate(vs):
                nodes[node].inputs[i].default_value = v
    last = sock(nodes[-1].outputs, case["out"]) if "out" in case else first_out(nodes[-1])
    tree.links.new(last, out.inputs[0])
    scene.compositing_node_group = tree
    return tree


def reference(d, inp, w, h, names):
    scene = bpy.context.scene
    scene.render.engine = "BLENDER_WORKBENCH"
    scene.render.resolution_x, scene.render.resolution_y = w, h
    scene.render.resolution_percentage = 100
    scene.render.use_compositing = True
    scene.render.image_settings.file_format = "OPEN_EXR"
    scene.render.image_settings.color_depth = "32"
    scene.render.image_settings.color_mode = "RGBA"
    scene.view_settings.view_transform = "Standard"
    px = load_f32(inp, w, h)
    img = bpy.data.images.new("kiln_in", w, h, alpha=True, float_buffer=True)
    img.colorspace_settings.name = "Linear Rec.709"
    img.alpha_mode = "PREMUL"
    img.pixels.foreach_set(px[::-1].reshape(-1))
    img.pack()
    times = {}
    for name in names:
        case = ALL[name]
        tree = build(scene, case, img)
        path = os.path.join(d, name + ".blender.exr")
        scene.render.filepath = path
        t0 = time.time()
        bpy.ops.render.render(write_still=True)
        times[name] = time.time() - t0
        a, ow, oh = exr_to_np(path)
        assert (ow, oh) == (w, h), (ow, oh)
        save_f32(os.path.join(d, name + ".blender.f32"), a)
        bpy.data.node_groups.remove(tree)
        if "kiln" in case:
            with open(os.path.join(d, name + ".kiln"), "w") as f:
                f.write(case["kiln"] + "\n")
    with open(os.path.join(d, "blender_times.json"), "w") as f:
        json.dump(times, f, indent=1)


def load_specs(d, names):
    # <case>.json: kiln-bridge's own node spec of <case>.kiln (`comp_spec <case>.kiln`).
    for n in names:
        with open(os.path.join(d, n + ".json")) as f:
            ALL[n] = json.load(f)


def box(x, k=7):
    # Uniform k x k mean (valid region) via cumulative sums.
    c = np.cumsum(np.cumsum(np.pad(x, ((1, 0), (1, 0))), 0), 1)
    return (c[k:, k:] - c[:-k, k:] - c[k:, :-k] + c[:-k, :-k]) / (k * k)


def ssim1(x, y):
    c1, c2 = 0.01 ** 2, 0.03 ** 2
    mx, my = box(x), box(y)
    n = 49.0
    sxx = (box(x * x) - mx * mx) * n / (n - 1)
    syy = (box(y * y) - my * my) * n / (n - 1)
    sxy = (box(x * y) - mx * my) * n / (n - 1)
    s = ((2 * mx * my + c1) * (2 * sxy + c2)) / ((mx * mx + my * my + c1) * (sxx + syy + c2))
    return float(s.mean())


def display(a):
    # Standard view: clamp, sRGB OETF.
    x = np.clip(a[..., :3].astype(np.float64), 0, 1)
    return np.where(x <= 0.0031308, 12.92 * x, 1.055 * np.power(x, 1 / 2.4) - 0.055)


def compare(d, names, w, h):
    rows = []
    for name in names:
        b = load_f32(os.path.join(d, name + ".blender.f32"), w, h)
        k = load_f32(os.path.join(d, name + ".kiln.f32"), w, h)
        db, dk = display(b), display(k)
        s = min(ssim1(db[..., c], dk[..., c]) for c in range(3))
        lin = np.abs(b.astype(np.float64) - k)
        rel = lin[..., :3].mean() / max(1e-6, np.abs(b[..., :3]).mean())
        rows.append({"case": name, "ssim": s, "max_abs": float(lin.max()), "mean_rel": float(rel),
                     "alpha_max": float(lin[..., 3].max()), "disp_max": float(np.abs(db - dk).max())})
        chm = [float(lin[..., c].max()) for c in range(3)]
        print(f"{name:<28} ch_max {chm[0]:.3g},{chm[1]:.3g},{chm[2]:.3g}  ssim {s:.5f}  disp_max {rows[-1]['disp_max']:.4f}  lin_max {lin.max():.4g}  mean_rel {rel:.2e}  a_max {lin[..., 3].max():.3g}")
    with open(os.path.join(d, "parity.json"), "w") as f:
        json.dump(rows, f, indent=1)


argv = sys.argv[sys.argv.index("--") + 1:]
if argv[0] == "input":
    make_input(argv[1], argv[2], int(argv[3]), int(argv[4]))
elif argv[0] == "raw":
    a, w, h = exr_to_np(argv[1])
    os.makedirs(argv[2], exist_ok=True)
    save_f32(os.path.join(argv[2], "in.f32"), a)
    print("RAW", w, h, "max", float(a[..., :3].max()), "alpha", float(a[..., 3].min()), float(a[..., 3].max()))
elif argv[0] == "ref":
    names = argv[5:] or list(CASES)
    reference(argv[1], argv[2], int(argv[3]), int(argv[4]), names)
elif argv[0] == "spec":
    load_specs(argv[1], argv[5:])
    reference(argv[1], argv[2], int(argv[3]), int(argv[4]), argv[5:])
elif argv[0] == "cmp":
    names = argv[4:] or list(CASES)
    compare(argv[1], names, int(argv[2]), int(argv[3]))
elif argv[0] == "list":
    print(" ".join(CASES))
