# kiln patch k47: bake Blender's AgX looks into 57^3 cubes on jolteon's AgX cube domain (E-Gamut lg2), with
# Blender's own PyOpenColorIO, the way Blender chains them (libocio_display_processor.cc): LookTransform(scene_linear
# -> look process space), then the AgX view with looks bypassed. Output: <name>.u16.z (zlib of u16 LE, red fastest,
# value = display 2.4-encoded / 65535), the layout of kiln_agx_srgb.u16.
#   blender -b --factory-startup --python bake_looks.py -- <out_dir>
import bpy, os, sys, zlib
import numpy as np
import PyOpenColorIO as OCIO
out_dir = sys.argv[sys.argv.index("--") + 1]
cfg = OCIO.Config.CreateFromFile(os.path.join(bpy.utils.resource_path('LOCAL'), 'datafiles', 'colormanagement', 'config.ocio'))
M = np.array([0.5593711, 0.30478334, 0.13584556, 0.076220706, 0.7879718, 0.13580747, 0.06552671, 0.16454676, 0.7699265]).reshape(3, 3)
Mi = np.linalg.inv(M)
def chain(look):
    g, src = [], "Linear Rec.709"
    if look:
        g.append(OCIO.LookTransform(src=src, dst="AgX Log", looks=look)); src = "AgX Log"
    d = OCIO.DisplayViewTransform(src=src, display="sRGB", view="AgX"); d.setLooksBypass(bool(look)); g.append(d)
    return cfg.getProcessor(OCIO.GroupTransform(g)).getDefaultCPUProcessor()
def bake(look, n=57):
    p = np.linspace(0, 1, n)
    b, g, r = np.meshgrid(p, p, p, indexing="ij")
    lin = (2.0 ** (np.stack([r, g, b], -1).reshape(-1, 3) * 24.9999988 - 12.47393)) @ Mi.T
    o = lin.astype(np.float32).copy(); chain(look).applyRGB(o)
    o = np.clip(o, 0, 1); o = np.where(o <= 0.04045, o / 12.92, ((o + 0.055) / 1.055) ** 2.4)
    return np.round(np.clip(o ** (1 / 2.4), 0, 1) * 65535).astype("<u2").reshape(-1)
for name in ["Punchy", "Greyscale", "Very High Contrast", "High Contrast", "Medium High Contrast", "Base Contrast",
             "Medium Low Contrast", "Low Contrast", "Very Low Contrast"]:
    slug = name.lower().replace(" ", "_")
    open(os.path.join(out_dir, slug + ".u16.z"), "wb").write(zlib.compress(bake("AgX - " + name).tobytes(), 9))
    print("baked", name)
