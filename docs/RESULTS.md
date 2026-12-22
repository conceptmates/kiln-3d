# Measured results (alpha)

The numbers quoted in the README, with hardware and method. Everything below ran on one **laptop NVIDIA GeForce
RTX 3050 (4 GB)**, Linux, Vulkan (Kiln) and OptiX (Cycles), Blender 5.3.1, with no other GPU job running during a
timed run. Times are medians of warm frames; the first frame (load, shader compile) is excluded.

## Renderer: hero frame

Scene: the CC0 Vintage Microscope (Poly Haven) on a grey seamless studio sweep, lit only by the CC0 Studio Small 03
HDRI. Frame 45 of a camera orbit, 1024×1024, AgX view transform in every engine. SSIM is scikit-image
`structural_similarity` on 8-bit RGB (`channel_axis=-1`, `data_range=255`). The assets are not included in this
repository.

| Engine | Settings | ms / frame | Peak VRAM | SSIM vs EEVEE | SSIM vs Cycles |
|---|---|---:|---:|---:|---:|
| Blender Cycles | GPU (OptiX), 128 spp, OIDN denoise | 7,413 | 1,314 MiB | 0.908 | 1 |
| Blender EEVEE | 64 TAA samples, ray tracing off | 748 | 1,575 MiB | 1 | 0.908 |
| Kiln `fast` final | 48 accumulated samples | **185** | 378 MiB | **0.981** | 0.908 |
| Kiln `fast` preview | 1 sample | 5.4 | 360 MiB | 0.977 | 0.907 |
| Kiln `pt` | 96 spp, Kiln's à-trous denoiser | **1,663** | 222 MiB | | **0.982** |

Kiln `pt` sample sweep on the same frame (ms / SSIM vs Cycles): 4 spp 246 / 0.947, 8: 315 / 0.965,
16: 431 / 0.969, 32: 663 / 0.973, 64: 1,166 / 0.979, 96: 1,663 / 0.982, 128: 2,143 / 0.983. So Kiln reaches 0.95
at 8 spp (23× faster than Cycles) and 0.98 at 96 spp (4.5× faster).

Wide 1920×1080 frame 45 (the README image): Cycles 13,779 ms / 1,762 MiB vs Kiln `pt` 96 spp 3,150 ms / 293 MiB,
SSIM 0.987. A 90-frame 1920×1080 clip: EEVEE median 990 ms vs Kiln `fast` final 380 ms, per-frame SSIM vs EEVEE
0.986 minimum, no frame below 0.98.

Remaining `pt` gap: the denoiser (5×5 à-trous vs OIDN: grain in soft shadows), fine object detail, and Kiln
2–3% darker in shadows and chrome.

## Renderer: test scenes

14 scenes (4 generic scenes built in Blender for these tests, 10 third-party scenes not included here):

- `fast` preview: 7–15 ms a frame, SSIM ≥ 0.95 vs EEVEE on 14 of 14.
- `fast` final: SSIM ≥ 0.98 vs EEVEE on 10 of 14, at 4–5× EEVEE's speed. The 4 below 0.98 need screen-space
  reflections and shading alignment.

## Agent test

Claude Code makes the same 4 short videos two ways, starting from the same prepared scenes:

- **K:** through Kiln's MCP server (`kiln mcp`);
- **A':** by writing Blender Python and running headless Blender.

Each route ran every video twice (8 runs per route). Values are medians per run; minutes exclude time spent
waiting for the shared GPU.

| | Kiln MCP | Blender Python | |
|---|---:|---:|---|
| tokens | 150k | 675k | **4.5× fewer** |
| tool calls | 11 | 17.5 | −37% |
| minutes | 3.85 | 6.86 | −44% |
| failed runs | **0 / 8** | 2 / 8 | |
| cost | $0.29 | $1.22 | **4.2× cheaper** |

A blind judge (videos unlabelled, 4 judgings per video, scores 0–10) gave:

| | Kiln MCP | Blender Python |
|---|---:|---:|
| motion graphics | 8.30 | 8.29 |
| character | 7.38 | 7.34 |
| toon | 7.24 | 7.84 |
| product | 7.21 | no video |

Without product the means are 7.64 vs 7.82; the 0.18 gap is inside twice the judge's own noise (0.40).

## Elsewhere

- [COMP.md](COMP.md): compositor speed and Blender parity (154 cases).
- [RIG.md](RIG.md): skinning and automatic-weights speed and parity with Blender.
- [SHORTS.md](SHORTS.md): 10 real shorts rendered natively against Blender, and what blocks 0.98.

## README gallery

Rendered 2026-12-21 at commit fe4384b with `kiln-render-bench --ir` (the renderer's benchmark binary, which loads a
`.kiln` scene the way `kiln mcp` does and keeps one resident session), on the same laptop RTX 3050, load average
below 4 at the start, under the GPU lock. Times are the median of warm frames (first frame excluded: 5 warm frames
for `pt`, 9 for `fast`, 89 for the orbit). The image is the frame the run saved. The `pt` denoiser is Intel Open
Image Denoise, loaded at run time ([KILN_PATCHES.md](../vendor/jolteon/KILN_PATCHES.md), k41). Blender references:
Blender 5.3.1 headless, same frame and resolution, EEVEE with each file's own settings, Cycles OptiX 128 spp +
OIDN; the time is the second render in the same process. SSIM as above (8-bit RGB, `channel_axis=-1`).

Four engines, microscope scene, frame 45, 1024×1024 (the Blender tiles and times are the hero-frame row above;
the world HDRI was re-saved as a ZIP EXR because Kiln does not read PIZ EXR yet):

| Kiln | ms / frame | Peak VRAM | SSIM vs Cycles | SSIM vs EEVEE |
|---|---:|---:|---:|---:|
| `pt`, 96 spp, OIDN | 1,492 | 203 MiB | **0.989** | 0.908 |
| `fast` final, 48 samples | 216 | 267 MiB | 0.908 | **0.981** |

Test scenes (the 4 start scenes of the second agent-test round below; procedural, with CC0 Poly Haven textures on
product and character), frame 45, 1280×720:

| Scene | Kiln | Kiln ms / frame | Blender ms / frame | SSIM | Known gaps (Kiln's own drop lines) |
|---|---|---:|---:|---:|---|
| product | `pt` 96 spp | 2,083 | Cycles 16,327 | 0.977 vs Cycles | glass on 1 material renders dark |
| character | `pt` 96 spp | 550 | Cycles 9,462 | 0.969 vs Cycles | |
| motion graphics | `fast` 48 samples | 77 | EEVEE 639 | 0.994 vs EEVEE | |
| toon | `fast` 48 samples | 177 | EEVEE 851 | 0.958 vs EEVEE | toon ramp on 13 materials (flat colour), Line Art |

Orbit GIF: the microscope's 90-frame camera orbit, `fast` final 48 samples at 960×540, median 110 ms a frame;
encoded to a 640×360, 24 fps, 192-colour GIF with ffmpeg (`palettegen` / `paletteuse`).

## Agent test, second round

A later round with revised start scenes (fixes to the 4 scenes after the first judge's notes; CC0 Poly Haven
textures and HDRI on product and character) and a stricter blind judge (v2: 4 judgings per video, scores 0–10;
its own noise, measured: mean per-video SD 0.25, max 0.48). 24 runs = 4 videos × 2 runs × 3 routes, Claude Code
with the same model and a 30-minute / 80-turn cap per run, Kiln binaries pinned to one build before this README:

| | Blender Python | Kiln MCP, Blender finals | Kiln MCP, native renderer |
|---|---:|---:|---:|
| failed runs | 1 / 8 | 0 / 8 | 0 / 8 |
| tokens (median) | 672k | 145k | 267k |
| cost per run (median) | $1.23 | $0.31 | $0.33 |
| judge mean | 7.73 | 7.72 | 7.43 |
| product / character / motion / toon | 7.17 / 7.53 / 7.99 / 7.96 | 7.42 / 7.66 / 8.31 / 7.46 | 7.28 / 7.56 / 8.11 / 6.76 |

The start scenes alone scored 6.03 / 7.30 / 6.83 / 5.83. The native route's median tokens are pulled up by the
motion-graphics runs (806k and 1.1M); without them its median is 170k (Blender Python 784k). The native toon
videos lost most: that build dropped the toon ramp (flat colour) and drew thin outlines.

The README's "Agents made these" image shows, for each video, the run with the highest judge mean among the 16 Kiln
runs (both Kiln routes), frame 45 of 60: motion graphics 8.40, character 7.70, product 7.65, toon 7.53. All four
are "Kiln MCP, Blender finals" runs (rendered by EEVEE through Kiln's bridge). The best native runs scored 8.15,
7.65, 7.33 and 6.88. For motion graphics and toon the highest-scoring video overall was a Blender Python run (8.53,
8.15).

## Native finals vs Blender-bridge finals

`kiln render` and the MCP `render` tool render finals natively unless the native renderer would drop something
([CLI.md](CLI.md)). On 12 scenes (the 4 start scenes and 8 agent-edited versions of them), all routed native,
finals of frames 0, 30 and 59 at 1920×1080, wall time including process start: native `fast` final 2.0–11.0 s
vs `blender` mode 10.5–36.6 s per scene (start scenes: toon 2.0 vs 10.5 s, product 3.9 vs 32.8 s, motion
graphics 11.0 vs 15.9 s, character 2.3 vs 11.9 s).

Correction (2026-12-22): this section used to call all 12 `blender` mode times "Blender bridge". Eight were Blender
itself, including toon and motion graphics. Four (product, character and one agent-edited version of each) had run
on a standalone Cycles build instead, because `KILN_CYCLES` was set on that machine; leave it unset to render in
Blender. The four scenes are still to be timed again with Blender.
