# SPDX-License-Identifier: GPL-3.0-or-later
"""sssim.py REF.png A.png [B.png ...]: SSIM with a Gaussian of sigma 1.5 on Rec.709 luminance, 5 px border cropped, in plain
numpy + PIL. Prints `<file>: ssim X`."""
import sys
import numpy as np
from PIL import Image

def load(p):
    return np.asarray(Image.open(p).convert("RGB"), dtype=np.float64)[::-1] / 255.0  # Blender's rows are bottom-up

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

if __name__ == "__main__":
    ref = load(sys.argv[1])
    for p in sys.argv[2:]:
        print(f"{p}: ssim {ssim(ref, load(p)):.5f}")
