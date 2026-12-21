---
name: Render difference
about: A Kiln render looks different from Blender (EEVEE / Cycles), or fast differs from pt
labels: render-difference
---

**Scene file**
<!-- Attach a .kiln file, or a .glb + extras.json, or a small .blend. Only assets you may share (your own or CC0). -->

**Commands**
<!-- One per side, same frame and resolution, e.g.:
kiln render scene.kiln --mode fast --frames 30 -o kiln.png
kiln render scene.kiln --mode blender --engine eevee --frames 30 -o blender.png -->

**Images**
<!-- Both renders, and a crop of the area that differs. -->

| Kiln | Blender |
|---|---|
| | |

**What differs**
<!-- e.g. a shadow is missing, reflections are too dark, a texture is not mapped. SSIM if you measured it
(scikit-image structural_similarity, 8-bit RGB, channel_axis=-1, data_range=255). -->

**Versions**
- Kiln commit (`git rev-parse --short HEAD`):
- Kiln mode and settings (fast / pt, spp):
- Blender version and engine:
- OS, GPU and driver:
