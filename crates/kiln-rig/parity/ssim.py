# SPDX-License-Identifier: GPL-3.0-or-later
"""SSIM (Gaussian σ 1.5, luminance) and max abs diff between PNGs, with Blender's python + numpy.
blender -b --python ssim.py -- ref.png a.png [b.png ...]"""
import bpy, numpy as np, sys

def load(p):
    im = bpy.data.images.load(p)
    w, h = im.size
    a = np.array(im.pixels[:], dtype=np.float64).reshape(h, w, 4)[:, :, :3]
    return a

def blur(x):
    r = np.arange(-5, 6)
    g = np.exp(-r * r / (2 * 1.5 ** 2)); g /= g.sum()
    x = np.apply_along_axis(lambda v: np.convolve(v, g, "same"), 0, x)
    return np.apply_along_axis(lambda v: np.convolve(v, g, "same"), 1, x)

def ssim(a, b):
    la, lb = a @ [0.2126, 0.7152, 0.0722], b @ [0.2126, 0.7152, 0.0722]
    c1, c2 = 0.01 ** 2, 0.03 ** 2
    ma, mb = blur(la), blur(lb)
    va, vb, cv = blur(la * la) - ma * ma, blur(lb * lb) - mb * mb, blur(la * lb) - ma * mb
    s = ((2 * ma * mb + c1) * (2 * cv + c2)) / ((ma * ma + mb * mb + c1) * (va + vb + c2))
    return s[5:-5, 5:-5].mean()

a = sys.argv[sys.argv.index("--") + 1:]
ref = load(a[0])
for p in a[1:]:
    b = load(p)
    d = np.abs(ref - b)
    print(f"{p}: ssim {ssim(ref, b):.5f} max_abs {d.max():.4f} pixels>1/255 {(d.max(axis=2) > 1/255).sum()}")
