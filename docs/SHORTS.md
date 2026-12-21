# The shorts, natively (Phase 2 measurement, 2026-12-21)

Goal: "our shorts fully native, no Blender". The 10 shorts (from a separate video project, not in this
repository: procedural sets plus 2D character cards driven per frame from `data/frames.json`, EEVEE,
1080×1920, 16 samples, Standard view) were brought into Kiln the way an agent can today and rendered
by `kiln render` in both modes, against Blender rendering the same frame with its own engine.

## Method

Per short, first / mid / last non-dissolve frame, 540×960 (`--scale 0.5`), Blender 5.3.1 headless:

1. The short's own `scene.py` drives the frame (its render loop replaced by a snapshot driver), then
   the Phase 0 exporter writes `scene.glb` (glTF) + `extras.json` (Kiln extras), and Blender renders
   `blender.png` (EEVEE, the file's settings).
2. `kiln import scene.glb --extras extras.json -o scene.kiln`, then `kiln render --mode fast|pt`.
3. SSIM (Gaussian, luminance) against `blender.png`; the import's `drop` lines are listed.
4. Probes: the same `.kiln` with two text edits standing in for fixes (camera `fit=vertical` lens
   and card alpha), to find what blocks 0.98.

Two workarounds were needed before anything imported (both are blockers below, now fixed): WebP card
images re-saved as PNG for the glTF, and `texCoord: -1` rewritten to 0. The measurement scripts and
per-frame data are not included in this repository.

## Results, third pass: camera fit, missing UVs, camera-only ink (all ten)

The same snapshot frames and method as the second pass, after three renderer fixes: `fit=vertical` cameras use the
sensor height, textures on meshes without a UV map sample (0,0) as Blender does, and the inverted-hull ink is
camera-only in `pt` (so inked objects get world light). Mean SSIM of the 3 frames against Blender:

| short | fast before | fast after | pt before | pt after |
|---|---|---|---|---|
| bus-ark | 0.668 | 0.957 | 0.620 | 0.953 |
| chipcourt | 0.627 | 0.970 | 0.566 | 0.971 |
| conchwar | 0.634 | 0.959 | 0.610 | 0.959 |
| mallden | 0.546 | 0.954 | 0.484 | 0.894 |
| mirror-private | 0.546 | 0.957 | 0.526 | 0.957 |
| ratlawyer | 0.526 | 0.979 | 0.540 | 0.973 |
| shoecomputer | 0.588 | 0.973 | 0.574 | 0.970 |
| swordfine | 0.493 | 0.968 | 0.488 | 0.963 |
| uston | 0.495 | 0.963 | 0.480 | 0.961 |
| wardrobe | 0.617 | 0.955 | 0.564 | 0.924 |
| **mean** | **0.574** | **0.964** | **0.545** | **0.953** |

"Before" is the second pass without probes. Still open for 0.98: depth of field and EEVEE contact shadows / AO.

## Results, second pass: `kiln blender import`, no workarounds

The same snapshot frames, now `kiln blender import fNNNN/scene.blend -o scene.kiln` (Blender exports, Kiln
imports; nothing edited by hand), then `kiln render --mode fast|pt`. The one probe left is the camera-fit
text edit (blocker 2, lens × 36 / sensor_height on `fit=vertical` cameras).

| short | SSIM fast | SSIM pt | fast, cam fit | pt, cam fit | `blender import` ms | fast / pt ms |
|---|---|---|---|---|---|---|
| bus-ark | 0.668 | 0.620 | 0.959 | 0.854 | 1309 | 1017 / 1343 |
| chipcourt | 0.627 | 0.566 | 0.943 | 0.815 | 1326 | 1020 / 1438 |
| conchwar | 0.634 | 0.610 | 0.951 | 0.898 | 4139 | 2375 / 2774 |
| mallden | 0.546 | 0.484 | 0.949 | 0.797 | 5679 | 2954 / 2976 |
| mirror-private | 0.546 | 0.526 | 0.955 | 0.894 | 8724 | 5064 / 5445 |
| ratlawyer | 0.526 | 0.540 | 0.826 | 0.825 | 3648 | 2384 / 3016 |
| shoecomputer | 0.588 | 0.574 | 0.863 | 0.804 | 5927 | 3933 / 4755 |
| swordfine | 0.493 | 0.488 | 0.907 | 0.837 | 2319 | 1890 / 1555 |
| uston | 0.495 | 0.480 | 0.895 | 0.838 | 1664 | 1164 / 1516 |
| wardrobe | 0.617 | 0.564 | 0.955 | 0.829 | 2404 | 1995 / 1524 |
| **mean** | **0.574** | **0.545** | **0.920** | **0.839** | 3714 | 2380 / 2634 |

Against the first pass (means): fast 0.417 → 0.574, pt 0.162 → 0.545, and fast with only the camera probe
0.920 (first pass, camera + card probes: 0.906). Wall times are one cold process per frame with the box
shared with other jobs (load 4–40), so compare them only within a row. The import's only drops are
the texture-coordinate ones below; everything else that used to need a hand fix is now carried:

- WebP cards (`EXT_texture_webp`) decode in kiln-io (`image-webp`, MIT OR Apache-2.0).
- `texCoord: -1`: in all 8 cases it is Texture Coordinate → UV on a mesh **without a UV map** (not
  Generated/Object). Blender reads (0,0); Kiln keeps the texture on UV0, records
  `x={"texcoord":{"base":{"coord":"uv","missing_uv_on":[...]}}}` and drops
  `material.<m>.base.texcoord (UV map missing on the mesh (Blender reads (0,0)); rendered with UV0)`:
  x_barnwall, x_concrete, x_stone, x_tubewrap, x_wallc, x_wallg, x_wallp, x_wallpaper, x_wood.
- Card materials export with alpha blend; Backfacing → Transparent exports as back-face cull (the ink).

Tools: `tools/native2_short.sh`, `camfit.py`, `table2.py`, results in `results2.json` and `<frame>/k2/`.

## Results, first pass

| short | SSIM fast | SSIM pt | fast, cam + card fixed | native fast / pt ms | Blender EEVEE ms warm (cold) |
|---|---|---|---|---|---|
| bus-ark | 0.633 | 0.229 | 0.932 | 962 / 1133 | 806 (4071) |
| chipcourt | 0.451 | 0.034 | 0.937 | 759 / 1033 | 365 (3734) |
| conchwar | 0.432 | 0.217 | 0.915 | 895 / 1167 | 887 (3785) |
| mallden | 0.494 | 0.192 | 0.919 | 1614 / 933 | 835 (7371) |
| mirror-private | 0.294 | 0.123 | 0.881 | 518 / 800 | 424 (2016) |
| ratlawyer | 0.465 | 0.039 | 0.895 | 746 / 967 | 342 (1812) |
| shoecomputer | 0.366 | 0.131 | 0.892 | 538 / 800 | 282 (2027) |
| swordfine | 0.321 | 0.069 | 0.926 | 579 / 867 | 369 (1956) |
| uston | 0.345 | 0.188 | 0.879 | 532 / 767 | 287 (1785) |
| wardrobe | 0.572 | 0.374 | 0.880 | 588 / 867 | 446 (3292) |

SSIM is the mean of the 3 frames. Native times are kiln's own per-frame render lines (one cold
process per frame); Blender warm is the mean of the mid and last frames in one session, cold the
first. The engine is EEVEE in all 10 (no Cycles short). Import drops are harmless only:
`extras.gltf_export`, `modifiers_applied_in_glb`, `note`, `render.bench_overrides`, and outline /
point-light extras of objects in hidden sets. The real losses below are silent (not reported as drops).

## Blockers for ≥ 0.98, ranked by shorts unblocked

Owner is the crate or area that has to change.

| # | Blocker | Shorts | Owner | Status (second pass) |
|---|---|---|---|---|
| 1 | `EXT_texture_webp` unsupported by kiln-io (every card is WebP) | 10 | kiln-io | fixed |
| 2 | Camera `fit=vertical` / `sensor_height` ignored: the 9:16 frame comes out ~1.5× too wide | 10 | kiln-render | open: the probe is worth +0.35 fast |
| 3 | pt ignores material `cull`: the inverted-hull ink covers inked objects in black | 10 (pt) | kiln-render | pt 0.16 → 0.55 with the ink exported `doubleSided false`; rest open |
| 4 | Card material (Emission × Transparent by image alpha) exported opaque: black card boxes | 10 | bridge export | fixed |
| 5 | Ink back faces hidden by Geometry.Backfacing → Transparent not reported as culling | 10 | bridge export | fixed |
| 6 | No `kiln blender import` (blend → .kiln) for agents | 10 | kiln-bridge | fixed (CLI; MCP entry requested) |
| 7 | kiln-io rejects `texCoord: -1` | 8 | kiln-io | fixed: carried + dropped; renderer should sample (0,0) without UV0 |
| 8 | Residual 0.83–0.96 → 0.98: missing-UV textures, depth of field, EEVEE contact shadows / AO, floor exposure | 10 | kiln-render | open |

Nothing in kiln-rig, kiln-comp, kiln-seq or kiln-parts blocks the frame render: the shorts have no
armatures (2D card rigs) and no Blender compositor or sequencer.

## Finishing in Kiln instead of ffmpeg (bus-ark, all 1637 frames)

Each short ends with ffmpeg in `RENDER.sh`: face glow (`curves=all='0/0 0.5/0 1/1',gblur=sigma=20`,
screen-blended at 0.4), ASS captions, the mix, NVENC. In Kiln that is one command:

```text
# finish.kiln
seq fps=30 res=1080x1920 frames=0..1636
strip shot images="frames/f####.jpg" frames=0..1636 ch=1
sound mix file=mix.wav frames=0..1636
# glow.kiln (kiln-comp, run on every frame on the GPU before the encode)
comp crush curves c=0:0,0.5:0,1:1 interp=natural
comp soft blur size=60,60 type=gauss
comp glow mix in=render b=soft fac=0.4 blend=screen

kiln seq render finish.kiln kiln.mp4 --comp glow.kiln --cq 18
```

Input: the short's Blender frames rendered exactly as `RENDER.sh` does (Blender 4.2 EEVEE, JPEG 95). The
voice track `mix.py` needs is not on the box, so `mix.wav` is a stand-in (mix.py's music and bird cues) given
to both sides. SSIM per frame on RGB, each file decoded with its own matrix (ffmpeg's untagged
`format=yuv420p` is BT.601; kiln-seq writes and tags BT.709):

| comparison | mean | min | p5 |
|---|---|---|---|
| Kiln vs ffmpeg without the `ass` filter | 0.9857 | 0.9737 | 0.9787 |
| Kiln vs ffmpeg as `RENDER.sh` (captions) | 0.9793 | 0.9637 | 0.9716 |
| Kiln **without** the glow vs ffmpeg without `ass` | 0.9805 | 0.9704 | 0.9732 |
| ffmpeg without `ass` vs with (what the captions cost) | 0.9866 | 0.9755 | 0.9798 |

SSIM hardly sees the glow (raw frames vs glowed: 0.990), so PSNR against the uncompressed ffmpeg glow
(every 8th frame) says more: ffmpeg's own NVENC file 37.0 dB, Kiln 34.4 dB, Kiln without glow 28.6 dB.
Kiln's encode floor (no glow vs raw frames) is 36.7 dB, so ~2 dB is left in the glow itself: the blur is
Blender's Gaussian (radius 3σ) where `gblur` is a recursive filter (its kernel shape alone is worth only
50 dB, so the rest is edge handling and 8-bit rounding between ffmpeg's filters). The curve was the big one: ffmpeg
`curves` is a natural cubic spline, Blender's an auto-handle Bezier (0.75 → 0.41 vs 0.22), so kiln-comp
`curves` now takes `interp=natural` (the bridge sends Blender the spline sampled at 33 points).

Wall time (whole pass, box shared): ffmpeg `RENDER.sh` 52.6 s (load 26), ffmpeg without `ass`
77.5 s (load 42), Kiln 39.0 s (load 18; 42 fps: JPEG decode 12 ms/frame on the CPU is the largest part,
composite + glow 7 ms submit), Kiln without glow 39.6 s. kiln-seq encodes NVENC `p4`, `RENDER.sh` `p7`
with a 14M/20M VBR cap; both `cq 18`.

Missing: **ASS captions**. kiln-seq `text` strips are one line, one font size and colour, no outline,
shadow or animation. Rendering `captions.ass` as written needs: an ASS parser (styles, `Dialogue`
timing, `\pos`, `\fscx/\fscy`, `\t(...)` transforms, `\an` alignment); text strips with outline
width/colour, shadow offset/colour, back colour, per-strip animated scale; and a glyph outline
stroker on the GPU path (ab_glyph gives outlines; a distance-field or stroke pass would do it). As a
first step, importing each `Dialogue` as a timed text strip with outline + shadow would cover the
shorts' captions (one style, `\pos` + a 70 ms scale-in); full libass parity (karaoke, clips,
vector drawings) is a separate project. Not faked here: the Kiln output has no captions.
