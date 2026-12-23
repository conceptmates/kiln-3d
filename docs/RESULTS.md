# Measured results (alpha)

The numbers quoted in the README, with hardware and method. Unless a row says Mac, everything below ran on one **laptop NVIDIA GeForce
RTX 3050 (4 GB)**, Linux, Vulkan (Kiln) and OptiX (Cycles), Blender 5.3.1, with no other GPU job running during a
timed run. Times are medians of warm frames; the first frame (load, shader compile) is excluded.

## At a glance

One laptop: NVIDIA RTX 3050 (4 GB), Linux, Blender 5.3.1. Method and all tables: below.

| Test | Blender | Kiln | Likeness |
|---|---:|---:|---|
| Room, one 1080p frame. Cycles 128 samples, `pt` 96 samples, both denoised | 41.5 s | **10.45 s** | SSIM 0.971 |
| Microscope, 1024². Cycles 128 samples, `pt` 96 samples, both denoised | 7.4 s | **1.9 s** | SSIM 0.990 |
| Microscope, 1024². EEVEE, `fast` with 48 samples | 748 ms | **185 ms** | SSIM 0.981 |
| Claude makes 4 short videos: Blender Python, Kiln (median of 8 runs) | 672k tokens, $1.23, 1 failed | **267k tokens, $0.33, 0 failed** | judge: 7.73 and 7.43 of 10 |

Notes: the sample counts differ, so the room and microscope rows are not equal work; SSIM says how close the pictures are
(1 = the same). The room: median of 49 Cycles frames (OptiX denoiser) and 68 Kiln frames (Open Image Denoise), with the graphics card to
itself, but other programs were using the processor.
The tokens and marks are for videos drawn by Kiln's own renderer, not through Blender. The microscope on the front page has
256 Kiln samples; the timed one has 96. Building a whole room took more tokens with Kiln: 2.2 to 5.2 million in five runs,
against 1.8 and 2.1 million in two runs with Blender Python.

We also wrote [12 official three.js examples](THREEJS_EXAMPLES.md) again as Kiln scenes, without copying
assets: 7,010 tokens against 18,531. three.js runs live in a web page, Kiln does not.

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

Wide 1920×1080 frame 45 : Cycles 13,779 ms / 1,762 MiB vs Kiln `pt` 96 spp 3,150 ms / 293 MiB,
SSIM 0.987 (with Open Image Denoise: 3,373 ms, SSIM 0.992; see below). A 90-frame 1920×1080 clip: EEVEE median 990 ms vs Kiln `fast` final 380 ms, per-frame SSIM vs EEVEE
0.986 minimum, no frame below 0.98.

Remaining `pt` gap: fine object detail and Kiln 2–3% darker in shadows and chrome. The denoiser gap (5×5 à-trous
vs OIDN: grain in soft shadows) is closed when Open Image Denoise is installed: next section.

## Renderer: `pt` denoiser (Open Image Denoise)

`pt` finals denoise with Intel Open Image Denoise 2.5.1 (official release, loaded at run time from `KILN_OIDN`) when
it is installed, else with Kiln's own denoiser. Settings: OIDN's `RT` filter, HDR linear beauty, first-hit albedo
and normal of the first sample (the mean over all samples only with `KILN_PT_AUX=avg`, off by default; with motion blur the mean over the poses), quality high; the albedo and normal are prefiltered first (OIDN's recipe) on
CUDA and CPU, and passed raw on Metal (prefiltering took 2.5–3.6 GB more unified memory on a 16 GB Mac).

**Method.** Four frames: the hero frame (1024², and the wide 1920×1080 version) and two of the generic test
scenes at 1920×1080 (`product_pbr` frame 30: bottle, glass and cube on a table; `character_anim` frame 8: a walking
figure on a floor). Reference = the mean of four Kiln `pt` renders at 1024 spp with independent seeds and no
denoiser (4,096 spp). Every image is scored against that reference: SSIM as above and PSNR, both on 8-bit RGB, over
the full frame and on a crop of the main soft shadow (hero: the microscope's shadow left of the stand, 416×192;
wide: 700×180; `product_pbr`: the floor and table shadows, 1740×440; `character_anim`: the shadow under the feet,
750×210). Cycles is Blender 5.3.1, 128 spp + OIDN on OptiX, from the runs above. Cycles is a different renderer, so
its score also counts the engines' (small) differences, not only noise; the "vs Cycles" column is the README metric.
Kiln times are medians of warm frames (3–4 per row), with the GPU otherwise idle, but on a machine
whose CPU was busy with other work (load ~30) during these runs (the Kiln-denoiser row is 1,805 ms here vs 1,663 ms in
the table above), so the CPU-side numbers (OIDN on the CPU) are pessimistic. The hero run further down (Kiln `pt` 96 + OIDN, 1.49 s) was rendered
with k41's raw aux on an idle machine.

SSIM / PSNR (dB) vs the 4,096-spp reference, full frame | shadow crop; ms = frame time; last column SSIM vs Cycles:

| Frame | Render | ms | Full SSIM | Full PSNR | Shadow SSIM | Shadow PSNR | vs Cycles |
|---|---|---:|---:|---:|---:|---:|---:|
| hero 1024² | Kiln `pt` 96, no denoiser | 1,644 | 0.911 | 37.2 | 0.786 | 32.2 | |
| | Kiln `pt` 96, Kiln's denoiser | 1,805 | 0.985 | 41.1 | 0.954 | 40.2 | 0.982 |
| | **Kiln `pt` 96 + OIDN** | 1,891 | **0.992** | **44.4** | **0.984** | **44.9** | **0.990** |
| | Kiln `pt` 416 + OIDN (Cycles' time) | 7,067 | 0.994 | 46.9 | 0.986 | 46.3 | |
| | Cycles 128 + OIDN | 7,413 | 0.987 | 38.2 | 0.980 | 35.8 | 1 |
| wide 1920×1080 | Kiln `pt` 96, no denoiser | 2,987 | 0.919 | 38.6 | 0.831 | 33.5 | |
| | Kiln `pt` 96, Kiln's denoiser | 3,235 | 0.989 | 43.4 | 0.967 | 41.1 | 0.987 |
| | **Kiln `pt` 96 + OIDN** | 3,373 | **0.994** | **46.7** | **0.987** | **45.1** | **0.992** |
| | Kiln `pt` 416 + OIDN (Cycles' time) | 13,253 | 0.995 | 48.9 | 0.989 | 46.9 | |
| | Cycles 128 + OIDN | 13,779 | 0.989 | 40.3 | 0.982 | 36.5 | 1 |
| `product_pbr` | Kiln `pt` 96, no denoiser | 4,461 | 0.825 | 34.0 | 0.702 | 31.9 | |
| | Kiln `pt` 96, Kiln's denoiser | 4,628 | 0.945 | 38.5 | 0.895 | 37.5 | 0.944 |
| | **Kiln `pt` 96 + OIDN** | 4,829 | **0.985** | **45.8** | **0.975** | **44.5** | **0.987** |
| | Kiln `pt` 256 + OIDN (≤ Cycles' time) | 12,147 | 0.986 | 46.6 | 0.976 | 45.0 | |
| | Cycles 128 + OIDN | 14,194 | 0.980 | 35.4 | 0.975 | 33.8 | 1 |
| `character_anim` | Kiln `pt` 96, no denoiser | 695 | 0.968 | 44.1 | 0.955 | 42.9 | |
| | Kiln `pt` 96, Kiln's denoiser | 895 | 0.996 | 48.8 | 0.994 | 48.7 | 0.993 |
| | **Kiln `pt` 96 + OIDN** | 1,088 | **0.997** | **52.2** | **0.996** | **51.7** | **0.994** |
| | Kiln `pt` 256 + OIDN (≤ Cycles' time) | 2,258 | 0.997 | 53.5 | 0.996 | 52.4 | |
| | Cycles 128 + OIDN | 4,916 | 0.994 | 46.8 | 0.993 | 45.9 | 1 |

Equal wall time: the largest measured spp whose frame time stays under Cycles'; 288 spp (`product_pbr`, 16.1 s)
and 768 spp (`character_anim`, 7.6 s) went over. One 1024-spp render without denoising scores 0.990 / 0.991 /
0.976 / 0.996 (full) against the 4-render reference, which bounds how far the reference itself is from converged.

Aux variants at 96 spp (full | shadow SSIM): prefiltered (default) 0.992 | 0.984, 0.994 | 0.987, 0.985 | 0.975,
0.997 | 0.996; raw aux 0.992 | 0.983, 0.994 | 0.987, 0.982 | 0.967, 0.997 | 0.996; raw aux flagged clean 0.992 |
0.983, 0.994 | 0.987, 0.969 | 0.936, 0.997 | 0.995 (hero, wide, `product_pbr`, `character_anim`). Prefiltering
matters on the glossy / glass product and costs 170–330 ms on the RTX 3050.

Denoise time per frame (ms; OIDN's own share of the frame time):

| Device | hero 1024² | 1920×1080 frames |
|---|---:|---:|
| RTX 3050, OIDN CUDA, prefiltered aux | 212 | 400–423 |
| RTX 3050, OIDN CUDA, raw aux | 44 | 81–91 |
| 12-core box CPU (loaded, see above), OIDN CPU, prefiltered aux | 9,234 | 8,744–17,567 |
| RTX 3050, Kiln's denoiser (GPU; its frame time minus the no-denoiser frame) | 161 | 167–247 |
| Apple M6 Mac, OIDN Metal, raw aux | 74 | 134 (`product_pbr`) |
| Apple M6 Mac, OIDN CPU, raw aux | 621 | 1,678 (`product_pbr`) |

On the Mac (Metal) the hero frame at 96 spp takes 1,914 ms with OIDN vs 1,736 ms with Kiln's denoiser; the first
OIDN frame of a process pays a one-time GPU kernel compile (a few seconds on Metal and CUDA).

Images: [shadow crop, Kiln's denoiser vs OIDN](img/oidn_shadow_crop.jpg) and
[hero frame, Kiln's denoiser / OIDN / Cycles](img/oidn_3up.jpg).

## Renderer: test scenes

14 scenes (4 generic scenes built in Blender for these tests, 10 third-party scenes not included here):

- `fast` preview: 7–15 ms a frame, SSIM ≥ 0.95 vs EEVEE on 14 of 14.
- `fast` final: SSIM ≥ 0.98 vs EEVEE on 10 of 14, at 4–5× EEVEE's speed. The 4 below 0.98 need screen-space
  reflections and shading alignment.

## Agent test

This is the first, older test; its Kiln videos were drawn by Blender through Kiln. The
[second round](#agent-test-second-round) also measures Kiln's own renderer, and is the one in the README.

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

## README gallery of 2026-12-21

The first README showed these pictures; of them, [the four engines](img/engines_2x2.jpg) is still here.

Rendered 2026-12-21 at commit fe4384b with `kiln-render-bench --ir` (the renderer's benchmark binary, which loads a
`.kiln` scene the way `kiln mcp` does and keeps one resident session), on the same laptop RTX 3050, load average
below 4 at the start, one GPU job at a time. Times are the median of warm frames (first frame excluded: 5 warm frames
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

The image [agents_made_these.jpg](img/agents_made_these.jpg) shows, for each video, the run with the highest judge mean among the 16 Kiln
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

The processor was busy with other jobs in 10 of the 12 runs (load 19 to 43 on 12 cores; the graphics card was free), so read these
times as rough.

Correction (2026-12-22): this section used to call all 12 `blender` mode times "Blender bridge". Eight were Blender
itself, including toon and motion graphics. Four (product, character and one agent-edited version of each) had run
on a standalone Cycles build instead, because `KILN_CYCLES` was set on that machine. `kiln render --engine cycles`
now always means Blender's Cycles and names its renderer. The four scenes are still to be timed again with Blender.
