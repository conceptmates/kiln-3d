# Twelve three.js examples in Kiln: measured

The scenes are in `examples/three`, each under 40 lines, written from the look and the maths of the official example
(three.js r188). No assets are copied: every texture and sky is made by a formula.

## 1. Made for AI

**Tokens** (o200k; original = the page's scripts and shaders without imports and comments):

| example | Kiln | three.js | ratio |
|---|---|---|---|
| buffergeometry | 350 | 1,196 | 0.29 |
| geometry_colors | 1,019 | 1,423 | 0.72 |
| geometry_extrude_shapes | 513 | 1,058 | 0.48 |
| geometry_minecraft | 672 | 1,542 | 0.44 |
| geometry_terrain | 474 | 1,354 | 0.35 |
| gpgpu_birds | 471 | 4,246 | 0.11 |
| instancing_dynamic | 455 | 1,199 | 0.38 |
| lights_spotlights | 542 | 1,091 | 0.50 |
| lines_colors | 946 | 1,722 | 0.55 |
| points_waves | 204 | 1,147 | 0.18 |
| shaders_ocean | 751 | 1,549 | 0.48 |
| shadowmap_pointlight | 613 | 1,004 | 0.61 |
| **all** | **7,010** | **18,531** | **0.38** |

Goal "at most half": met in total and by nine of 12. `geometry_colors` builds an icosahedron by hand,
`shadowmap_pointlight` builds its shell from rings, `lines_colors` carries the same Hilbert table as the original.

**First try.** Ten fresh agents (claude-sonnet-5-6), one task each, only the Kiln tools and the language card, at most
four fixes:

| task | edits until accepted | tokens written | is it what was asked? |
|---|---|---|---|
| spiral staircase, 24 steps | 4 | 3,236 | yes; its camera cuts off most of the stairs |
| 300 balls inside a 4 m sphere | 3 | 2,754 | yes, none outside, none touching |
| chain of 12 rings | 2 | 1,391 | yes, every ring turned 90 degrees |
| waving flag, 100x60 cells | 1 | 1,366 | yes, still at the pole; but the camera does not show the flag |
| wall clock with three hands | 2 | 3,848 | yes |
| gold torus knot on a pedestal | 1 | 1,301 | yes; the top of the knot is cut off |
| 200x200 terrain, green and white | 2 | 1,709 | **no**: all white, flat tops, and not in view |
| ball bouncing lower and lower | 2 | 2,046 | yes: 3.06, 1.83, 1.14, 0.75 m |
| 30 dominoes | 1 | 3,417 | yes, all fall in order |
| 200 arrows around a point | 2 | 1,887 | yes, along the motion within 2 degrees |

Accepted: 10 of 10. On the first edit: 3 of 10. Right in shape and motion: 9 of 10; right and well in view: 6 of 10.
22,955 tokens written in all. three.js was not measured the same way, so this is no comparison.

Changed because of these runs (not measured again): a list may be read above its first `push` (two of the refused edits
were correct code), the card gives the range of `noise` and `fbm` (the white terrain), and there are hints for calls
outside a block, `self`, `obj(colors=)` and mixed lists. Open: an edit reply that says when what was made is not in view.

## 2. Speed on the same graphics card

NVIDIA GeForce RTX 3050 Laptop, 1280x720, on a box with a load of 31 to 45 on 12 cores (both sides). three.js: Chrome 156,
renderer string `ANGLE (NVIDIA Corporation, NVIDIA GeForce RTX 3050 Laptop GPU/PCIe/SSE2, OpenGL 4.5.0)`. Kiln: `fast`,
median of 30 frames. "1 sample" is the preview, "8 samples" smooth edges and shadows.

| example | Kiln code, whole timeline, ms | three.js, page to first frame, ms | Kiln frame, 1 sample | Kiln frame, 8 samples | three.js frame | faster frame | Kiln triangles | three.js triangles |
|---|---|---|---|---|---|---|---|---|
| buffergeometry | 268 | 910 | 5.83 | 31.49 | 4.75 | three.js | 160,000 | 320,000 |
| geometry_colors | 90 | 160 | 6.05 | 31.78 | 3.80 | three.js | 9,068 | 246 |
| geometry_extrude_shapes | 30 | 142 | 4.72 | 17.66 | 1.26 | three.js | 5,608 | 4,694 |
| geometry_minecraft | 217 | 616 | 5.95 | 22.11 | 1.61 | three.js | 42,548 | 45,670 |
| geometry_terrain | 1,417 | 1,276 | 12.68 | 17.01 | 0.89 | three.js | 980,000 | 130,050 |
| gpgpu_birds | 482 | 1,060 | 6.06 | 14.87 | 4.28 | three.js | 3,072 | 3,074 |
| instancing_dynamic | 2,226 | 1,075 | 14.52 | 37.49 | 6.90 | three.js | 120,000 | 120,000 |
| lights_spotlights | 31 | 190 | 12.29 | 82.58 | 1.68 | three.js | 914 | 50 |
| lines_colors | 348 | 76 | 3.62 | 12.01 | 1.20 | three.js | 39,384 | 0 |
| points_waves | 434 | 127 | 6.45 | 15.02 | 2.98 | three.js | 9,920,000 | 0 |
| shaders_ocean | 17,917 | 448 | 8.19 | 27.00 | 5.58 | three.js | 980,012 | 64 |
| shadowmap_pointlight | 82 | 158 | 6.09 | 32.52 | 16.96 | Kiln | 40,058 | 9,212 |

**three.js draws a frame faster in 11 of 12**, often by 2 to 14 times. Kiln is faster only in the room with two point lights,
where three.js draws the scene again for each shadow. Kiln traces rays for every pixel; small rasterised scenes cannot be won that way.

The two build columns are not the same thing: Kiln's is the code alone, for all frames of the film, without the upload to the
graphics card; the page's includes loading the script and the first frame. `shaders_ocean` needs 17.9 s for its 61 frames,
because every frame of 491,401 moving vertices is stored; its waves are vertices, while the original moves four corners
and a picture. **One frame** of it takes 1.5 s of code at that load (0.35 s on a quiet Mac mini, 4.5 s at load 52), and 0.9
to 1.2 s for the whole command on the Mac mini.

Memory: Kiln's process holds 340 MB to 900 MB, `shaders_ocean` 3.8 GB (whole timeline). The page reports 8 to 137 MB of script
heap without its graphics process, so the two cannot be compared.

## 3. Detail

More detail than the original: `geometry_terrain` (980,000 triangles against 130,050), `shaders_ocean` (real waves instead of a
flat plane with a moving normal picture), `shadowmap_pointlight` (balls with real thickness, traced soft shadows),
`points_waves` and `lines_colors` (round solids instead of flat dots and one-pixel lines).
The same: `geometry_minecraft`, `gpgpu_birds`, `instancing_dynamic`, `lights_spotlights`, `geometry_extrude_shapes`, `geometry_colors`.
Less: `buffergeometry` has 160,000 triangles; the original draws 320,000 (both sides of each).

Where the look is behind the original: the box in `shaders_ocean` is one flat colour, the sky has fewer clouds;
`instancing_dynamic` has more dark tiles. `geometry_terrain` writes its mist into the vertex colours for one camera: move the camera and
the mist is wrong.

## 4. What was missing on the way

Reported to the workers of the engine, not solved here: `base_tex_filter=nearest` has no effect in `fast` and `pt`
(`geometry_minecraft` repeats every pixel eight times instead), `unlit` is darker in `pt` than in `fast`.
From the mesh side: round shapes and icosahedra as `verts` and `faces` for code (25 lines of `geometry_colors`).
In Kiln code: material values and vertex colours that change over time, state per vertex.
