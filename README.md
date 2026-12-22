<p align="center">
  <img src="docs/img/wordmark.svg" alt="Kiln" width="360">
</p>

<p align="center">
  <b>An open-source, agent-first 3D tool for making videos.</b><br>
  Scenes are small <code>.kiln</code> text files. Agents (and people) drive everything through one <code>kiln</code>
  command or an MCP server. A GPU renderer gives millisecond previews and path-traced finals, and Blender-identical
  finals when you need them.
</p>

<p align="center">
  <a href="LICENSE"><img alt="License: GPL-3.0-or-later" src="https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg"></a>
  <img alt="Status: alpha" src="https://img.shields.io/badge/status-alpha-orange.svg">
  <img alt="Rust 1.99+" src="https://img.shields.io/badge/rust-1.99%2B-informational.svg">
  <img alt="Platforms: Linux (Vulkan), macOS (Metal)" src="https://img.shields.io/badge/platforms-Linux%20%7C%20macOS-lightgrey.svg">
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#gallery">Gallery</a> ·
  <a href="#measured">Measured</a> ·
  <a href="#5-connect-claude-code-mcp">MCP</a> ·
  <a href="docs/INDEX.md">Docs</a> ·
  <a href="#roadmap">Roadmap</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

![Blender Cycles (128 spp, left) vs Kiln's path tracer (96 spp + OIDN, right), 1920×1080, laptop RTX 3050](docs/img/hero_cycles_vs_kiln_pt.jpg)

*Left: Blender 5.3.1 Cycles, 128 spp + OIDN, 13.8 s. Right: Kiln's path tracer, 96 spp + OIDN, 3.4 s. Same
scene, same laptop RTX 3050, 1920×1080; SSIM 0.992 (0.987 with Kiln's own denoiser). Scene assets are CC0 from Poly Haven (see [Credits](#credits)).*

> [!WARNING]
> **Kiln is alpha.** It works end to end on our own scenes and is tested on Linux + NVIDIA, but the file format,
> CLI and MCP replies can still change, there are no releases or prebuilt binaries yet, and the gaps listed under
> [What doesn't work yet](#what-doesnt-work-yet) are real. Expect rough edges; issues and reports are welcome.

## Why Kiln

- **Built for agents.** An MCP server with six tools (`scene`, `edit`, `inspect`, `render`, `wait`, `run`). Agents
  edit scenes as short `.kiln` text lines instead of writing Blender Python.
- **Text checks instead of screenshots.** `inspect` answers contacts, framing, occlusion and exposure as numbers, so
  an agent can check "does the mug sit on the table, is it in frame" without looking at a picture.
- **Fewer tokens, measured.** Claude Code made the same 4 short videos with **4.5× fewer tokens** and **4.2× lower
  cost** through Kiln's MCP server than by writing Blender Python, with 0 failed runs out of 8 (vs 2 of 8);
  blind-judged quality was within the judge's noise ([method](docs/RESULTS.md#agent-test)).
- **Fast on a laptop GPU.** `fast` previews take 7–15 ms a frame; the path tracer reaches SSIM 0.98 against Cycles
  4.5× faster than Cycles on a laptop RTX 3050 ([method](docs/RESULTS.md#renderer-hero-frame)).
- **Native finals by default, Blender when you want it.** `kiln render` and MCP `render` use Kiln's own renderer
  unless it would drop part of the scene; on 12 test scenes a 3-frame 1080p final took 2.0–11.0 s natively vs
  10.5–36.6 s in `blender` mode (8 of the 12 in Blender itself, 4 in standalone Cycles; [method](docs/RESULTS.md#native-finals-vs-blender-bridge-finals)). With Blender 5.3
  installed, the same scene renders in EEVEE or Cycles through a warm bridge process, for parity checks.
- **Open.** Rust, Vulkan on Linux, Metal on macOS, GPL-3.0-or-later.

## Gallery

Every image below is a single rendered frame (labels added, nothing retouched). Times are medians of warm frames on one laptop NVIDIA RTX 3050
(4 GB) under Linux; SSIM is scikit-image on 8-bit RGB. Method and raw numbers: [RESULTS.md](docs/RESULTS.md).

### Same scene, four engines

![2×2 grid: Blender Cycles, Blender EEVEE, Kiln pt and Kiln fast on the microscope scene](docs/img/engines_2x2.jpg)

*Frame 45 of the CC0 Vintage Microscope scene, 1024×1024, AgX in every engine. Top: Blender 5.3.1 Cycles (OptiX,
128 spp + OIDN, 7.4 s) and EEVEE (64 samples, 748 ms). Bottom: Kiln `pt` (96 spp, 1.49 s, SSIM 0.989 vs
Cycles; OIDN denoiser) and Kiln `fast` final (48 samples, 216 ms, SSIM 0.981 vs EEVEE). Kiln tiles rendered on
2026-12-21 (commit fe4384b); Blender tiles and times from the [hero-frame run](docs/RESULTS.md#renderer-hero-frame).
Method: [RESULTS.md](docs/RESULTS.md#readme-gallery).*

<p align="center">
  <img src="docs/img/orbit_fast.gif" alt="Kiln fast-mode orbit around the microscope" width="640">
</p>

*Kiln `fast` final (48 samples): the microscope's 90-frame camera orbit rendered at 960×540, 110 ms a frame,
shown as a 640×360, 24 fps GIF.*

### Kiln renders of our test scenes

<table>
  <tr>
    <td width="50%"><img src="docs/img/kiln_product_pt.jpg" alt="Product scene, Kiln pt"></td>
    <td width="50%"><img src="docs/img/kiln_character_pt.jpg" alt="Character scene, Kiln pt"></td>
  </tr>
  <tr>
    <td><b>Product / archviz</b> (the glass still renders too dark) · Kiln <code>pt</code>, 96 spp · 2.1 s a frame (Cycles: 16.3 s) · SSIM 0.977 vs Cycles 128 spp</td>
    <td><b>Character</b> (rigged, walk cycle) · Kiln <code>pt</code>, 96 spp · 550 ms a frame (Cycles: 9.5 s) · SSIM 0.969 vs Cycles 128 spp</td>
  </tr>
  <tr>
    <td><img src="docs/img/kiln_motion_fast.jpg" alt="Motion graphics scene, Kiln fast"></td>
    <td><img src="docs/img/kiln_toon_fast.jpg" alt="Toon scene, Kiln fast"></td>
  </tr>
  <tr>
    <td><b>Motion graphics</b> (bevelled text, bloom) · Kiln <code>fast</code>, 48 samples · 77 ms a frame (EEVEE: 639 ms) · SSIM 0.994 vs EEVEE</td>
    <td><b>Toon</b> (toon ramp and Line Art not rendered natively yet: flat colour) · Kiln <code>fast</code>, 48 samples · 177 ms a frame (EEVEE: 851 ms) · SSIM 0.958 vs EEVEE</td>
  </tr>
</table>

*1280×720, frame 45 of each 60-frame scene, rendered on 2026-12-21 (commit fe4384b); `pt` uses the OIDN denoiser.
Blender references: Blender 5.3.1, same frame and resolution. The scenes are our own procedural test scenes, with CC0 Poly Haven textures and HDRI on the product and character scenes (see
[Credits](#credits)). Method: [RESULTS.md](docs/RESULTS.md#readme-gallery).*

### Agents made these

![Four videos made by Claude Code through Kiln's MCP server: motion graphics, character, product, toon](docs/img/agents_made_these.jpg)

*Claude Code made each video from the same start scene and a written brief through Kiln's MCP server, with no
human help during the run. **Picked by score, not by eye:** for each video, the run with the highest blind-judge mean (4 judgings,
0–10) among the 16 runs that used Kiln. All four came from the route that renders finals with Blender EEVEE through
Kiln's bridge; the best runs rendered by Kiln's own renderer scored 8.15, 7.65, 7.33 and 6.88. Frame 45 of 60 each.
Scores and method: [RESULTS.md](docs/RESULTS.md#agent-test-second-round).*

## What works

- **The `.kiln` language and scene IR:** objects, meshes, materials, lights, cameras, animation curves,
  selectors, transactions; `kiln check` gives `file:line:col` errors with hints. glTF import/export.
- **GPU renderer** (patched Jolteon): `fast` raster + ray-query previews (7–15 ms a frame) and finals, and a `pt`
  path tracer. Vulkan on Linux, Metal on macOS.
- **MCP server** (`kiln mcp`): six tools (`scene`, `edit`, `inspect`, `render`, `wait`, `run`) with text checks for
  contacts, framing and exposure, so agents rarely need screenshots.
- **Parts catalog** (`kiln parts`): 9 primitives + 20 parametric parts, built on the Sculta modelling kernel.
- **Video:** the sequencer (`kiln seq`) with GPU compositing and hardware encoding (NVENC / VideoToolbox), and a
  GPU compositor (`comp` lines, 154 parity cases against Blender's compositor).
- **Rigging, Geometry Nodes subset, plugins:** armatures, IK, skinning, automatic weights; over MCP an agent adds a
  `biped_rig` part, fits it, binds the mesh and keys bones with no Blender, and bone and vertex positions match
  Blender's to within 2.2e-6 ([RIG.md](docs/RIG.md));
  scatter/array/grid/tube recipes ([GEO.md](docs/GEO.md)); `code` blocks that make and animate anything, compiled and
  sandboxed ([CODE.md](docs/CODE.md)); sandboxed WASM and Python plugins ([PLUGINS.md](docs/PLUGINS.md)).
- **Live viewer** (`kiln view`): orbit, scrub, play, reload on save; headless stills.
- **Blender, optional:** with Blender 5.3 installed, `--mode blender` renders the same scene in Blender (EEVEE or
  Cycles) through a warm bridge process; a standalone Cycles build runs only when asked for (`kiln-cycles`).

## What doesn't work yet

- No GUI editor: Kiln is CLI / MCP / viewer only.
- Fast finals reach SSIM ≥ 0.98 vs EEVEE on 10 of our 14 test scenes; the other 4 need screen-space reflections
  and shading alignment. The path tracer has a ~0.4 s fixed cost per frame, and without the optional OIDN library
  (`KILN_OIDN`) its built-in denoiser leaves grain in soft shadows. Glass renders too dark in some scenes.
- Our 10 2D-card "shorts" import natively and now average SSIM 0.964 (`fast`) and 0.953 (`pt`) against Blender,
  up from 0.574 / 0.545 (lowest: 0.894, `pt`); depth of field and EEVEE contact shadows are still open
  ([SHORTS.md](docs/SHORTS.md)).
- Toon / NPR looks (toon ramp, Line Art) are behind EEVEE; texture-painting and 2D-shape tools for agents are missing.
- Metal timings have not been re-measured on an idle Mac; Windows is untested.
- An MCP `edit` writes the scene file as Kiln prints it: comments, and changes made by hand while the server has the
  scene open, can be lost. Keep a copy (or use git) until this is fixed. `render out=` overwrites the file it is given.
- Rigid bodies, joints, cloth, wind and particles are native ([PHYSICS.md](docs/PHYSICS.md),
  [PARTICLES.md](docs/PARTICLES.md)); liquids, smoke and fire simulation, Grease Pencil, tracking and sculpting are
  reachable only through the Blender bridge. The full feature map is in [PLAN.md](docs/PLAN.md).

## Measured

All on one **laptop NVIDIA RTX 3050 (4 GB)**, Linux, Vulkan, Blender 5.3.1; method and raw tables in
[RESULTS.md](docs/RESULTS.md).

| Test | Blender | Kiln | Match |
|---|---:|---:|---|
| Path-traced final, 1024², Cycles 128 spp + OIDN vs Kiln `pt` 96 spp + OIDN (Kiln's own denoiser: 1.7 s, SSIM 0.98) | 7.4 s | **1.9 s** | SSIM 0.99 |
| Raster final, 1024², EEVEE vs Kiln `fast` final | 748 ms | **185 ms** | SSIM 0.981 |
| Final render, 12 test scenes, 3 frames at 1080p (wall time incl. start): `blender` mode (8 scenes in Blender, 4 in standalone Cycles) vs Kiln native `fast` | 10.5–36.6 s | **2.0–11.0 s** | native by default |
| Agent test: Claude makes the same 4 videos via Kiln MCP vs by writing Blender Python (medians, 8 runs each) | 675k tokens, $1.22, 2 failed runs | **150k tokens, $0.29, 0 failed runs** | 4.5× fewer tokens, 4.2× cheaper; blind-judged quality within judge noise |

Times are medians of warm frames. More numbers: [COMP.md](docs/COMP.md) (compositor), [RIG.md](docs/RIG.md)
(skinning), [SHORTS.md](docs/SHORTS.md) (real shorts).

## Quick start

### 1. Install

Rust 1.99 or newer. All dependencies are in the repo or on crates.io (`vendor/` holds the Jolteon and Sculta forks).

- **Linux (Vulkan):** a Vulkan driver with ray-query support (tested: NVIDIA), and `ffmpeg` (with NVENC for
  hardware encoding). `kiln view` needs X11 or Wayland.
- **macOS (Metal):** Apple silicon, Xcode command-line tools, and `ffmpeg` (VideoToolbox).
- **Optional, for cleaner path-traced finals:** [Intel Open Image Denoise](https://github.com/RenderKit/oidn/releases)
  2.x. Unpack the release for your platform (e.g. `oidn-2.5.1.x86_64.linux.tar.gz` or `oidn-2.5.1.arm64.macos.tar.gz`)
  in a folder of its own and set `KILN_OIDN` to it. `pt` renders then denoise with OIDN on the GPU (CUDA on NVIDIA,
  Metal on Apple silicon; CPU when the library has no GPU device for this machine). Without it they use Kiln's own
  denoiser.

```sh
git clone https://github.com/conceptmates/kiln-3d kiln && cd kiln
cargo build --release -p kiln-cli               # target/release/kiln
cargo install --path crates/kiln-cli            # or install `kiln` on your PATH, all features
cargo install --path crates/kiln-cli --no-default-features --features render   # lean: no Blender, viewer or plugins
```

Features: `render` (GPU fast/pt renderer), `oidn` (Open Image Denoise for `pt`, loaded at run time from
`KILN_OIDN`; no build-time dependency), `bridge` (Blender-identical mode, standalone Cycles), `viewer` (`kiln view`),
`plugins` (WASM/Python plugins), `seq` (video sequencer). All are on by default.

### 2. Check the machine

```sh
kiln doctor          # one line per check: ok / warn / fail, with a fix
kiln doctor --json
```

It checks the GPU backend (Vulkan on Linux, Metal on macOS), Open Image Denoise (`KILN_OIDN`), Blender 5.3 (`KILN_BLENDER`), standalone Cycles
(`KILN_CYCLES`), ffmpeg and its hardware encoder (NVENC or VideoToolbox, with a real test encode), the Python used
for plugins (`KILN_PYTHON`), a writable `KILN_HOME` (default `~/.kiln`) and a display for `kiln view`. Only the
GPU and ffmpeg are needed for fast previews and MP4s; the rest unlock Blender finals, plugins and the window.

### 3. Make a scene

A scene is a `.kiln` text file. Write a small one, then add catalog parts to it:

```sh
cat > demo.kiln <<'EOF'
kiln 1
scene demo
timeline fps=24 frames=0..47
render mode=fast res=1280x720
world color=0.05,0.05,0.06 strength=1
mat red base=0.8,0.1,0.1 rough=0.4
mesh box cube size=1 mat=red
obj Floor mesh=box pos=0,0,-0.5 scale=6,6,1
cam Cam lens=35 pos=0,-6,1.5 rot=80,0,0
light Sun sun strength=3 rot=-50,0,30
EOF
kiln parts list                                   # the catalog: 9 primitives + 20 parametric parts
kiln parts add demo.kiln table --name Table       # parts sit on z=0, origin at the bottom centre
kiln parts add demo.kiln bottle --name Bottle --at 0,0,0.75
kiln check demo.kiln                              # file:line:col errors with hints; exit 1 on error
kiln info demo.kiln
```

`kiln import scene.glb` turns a glTF file into a `.kiln` scene instead.

### 4. Render and view

```sh
kiln render demo.kiln --mode fast -o demo.png               # GPU raster preview, about a second
kiln render demo.kiln --mode pt --frames 0..47 -o demo.mp4  # path traced, MP4 through the hardware encoder
kiln render demo.kiln --mode blender --engine cycles -o final.png   # Blender-identical final (needs Blender)
kiln view demo.kiln                                         # live window: orbit, scrub, play; reloads on save
kiln view demo.kiln --once --out shot.png                   # headless still
```

Without `-o`, renders go to `renders/` next to the scene.

### 5. Connect Claude Code (MCP)

`kiln mcp` is a stdio MCP server with six tools: `scene`, `edit`, `inspect`, `render`, `wait`, `run`. Agents open a
scene, edit it in `.kiln` lines, check contacts and framing, render, and run plugins.

```sh
claude mcp add kiln -- kiln mcp                   # paths resolve against the folder Claude Code runs in
```

Or in a project's `.mcp.json`:

```json
{
  "mcpServers": {
    "kiln": { "type": "stdio", "command": "kiln", "args": ["mcp"] }
  }
}
```

Then ask, for example: "open demo.kiln, put a mug next to the bottle, check it sits on the table, render a fast
preview". `kiln mcp --project demo.kiln` opens a scene at start.

## Blender (optional)

Kiln does not need Blender. Install Blender 5.3 only for:

- `--mode blender` (and MCP `render mode=blender`): the same scene rendered by Blender's EEVEE or Cycles through a
  warm bridge process (`kiln-bridge`), for Blender-identical finals and parity checks;
- `kiln blender import file.blend`: Blender exports a `.blend` and Kiln imports it.

For Cycles jobs, a **standalone Cycles build** (the "Cycles pack", Apache-2.0) can render instead of
Blender: build Cycles, point `KILN_CYCLES` at its `install/cycles` binary and `KILN_OCIO` at Blender's
`config.ocio`, then ask for it by name: `--engine kiln-cycles`, or `engine=kiln-cycles` in the MCP `render` tool. It
fails with the reason when the build is missing or a scene needs something it lacks. `engine=cycles` is always
Blender's Cycles, whether `KILN_CYCLES` is set or not.

## Environment

| Variable | Default | What |
|---|---|---|
| `KILN_BLENDER` | `~/sdk/blender-5.3.1-linux-x64/blender`, then `blender` on `PATH` | Blender for `--mode blender` |
| `KILN_CYCLES` | none | standalone Cycles binary, used only by `engine=kiln-cycles` |
| `KILN_OCIO` | Blender's `config.ocio` under `~/sdk/blender-5.3.1-linux-x64` | colour config for standalone Cycles |
| `KILN_OIDN` | none (`pt` uses Kiln's own denoiser) | Open Image Denoise 2.x folder (the unpacked release; or its `lib` dir or library file); `off` disables it |
| `KILN_OIDN_DEVICE` | `auto` (a GPU when the library has one, else CPU) | `cuda`, `metal`, `hip`, `sycl` or `cpu` |
| `KILN_HOME` | `~/.kiln` | user plugins (`plugins/`), WASM cache |
| `KILN_PYTHON` | `python3` | interpreter for Python plugins and scripts |
| `KILN_MCP_LOCKS` | none | `a.lock:b.lock` held around each GPU job (shared GPU boxes) |
| `KILN_MCP_LOCK_WAIT` | `120` | seconds an inline check waits for those locks before `E_BUSY` |

Test-only variables (test scenes, GPU suites) are in [docs/DEV.md](docs/DEV.md).

More: [`docs/CLI.md`](docs/CLI.md) (every command), [`docs/PARTS.md`](docs/PARTS.md), [`docs/PLUGINS.md`](docs/PLUGINS.md),
[`docs/VIEWER.md`](docs/VIEWER.md); every doc is listed in [`docs/INDEX.md`](docs/INDEX.md).

## Roadmap

Kiln is being built in phases; the plan of record, with the full Blender → Kiln feature matrix, is
[docs/PLAN.md](docs/PLAN.md). In short:

- **Done (alpha):** the language and scene IR, CLI and MCP server, Blender bridge, plugins, parts catalog, viewer.
- **Now:** generic videos rendered natively, without Blender: closing the parity gaps above (screen-space
  reflections, toon ramp and Line Art, depth of field, the path tracer's denoiser), the sequencer and compositor,
  Geometry Nodes basics and rigs.
- **Next:** packs for studio work (Cycles, physics, FBX, OCIO), then simulation, then artist tools (sculpting,
  painting, Grease Pencil). A full interactive editor comes last and is optional for agents.

No dates are promised; [RESULTS.md](docs/RESULTS.md) is updated as things are measured.

## Contributing

Bug reports, render-difference reports (a Kiln frame that doesn't match Blender) and focused pull requests are
welcome. [CONTRIBUTING.md](CONTRIBUTING.md) covers building, testing, clippy and how to report a render difference
with a scene file; the issue templates ask for the same details.

## Credits

- **[Jolteon](https://github.com/wrong-nebula/jolteon)** (renderer), MIT: vendored and patched in `vendor/jolteon`
  (its `LICENSE` kept; patches in [KILN_PATCHES.md](vendor/jolteon/KILN_PATCHES.md)). Files with
  a licence of their own there: ports of OpenEXR's DWA and PIZ codecs (BSD-3-Clause), ports of parts of Blender Cycles
  (Apache-2.0, BSD-3-Clause) and AgX tables baked from Blender's colour config (GPL-2.0-or-later). Texts and places:
  [LICENSES](LICENSES/README.md).
- **[Sculta](https://github.com/wrong-nebula/sculta)** (modelling kernel for the parts catalog), GPL-3.0-or-later:
  vendored in `vendor/sculta` (its `LICENSE` kept; [KILN_PATCHES.md](vendor/sculta/KILN_PATCHES.md)).
- **[Open Image Denoise](https://github.com/RenderKit/oidn)** (Intel), Apache-2.0: not included in this repository;
  `pt` loads the library at run time when `KILN_OIDN` points at an official release (Kiln declares the few C
  functions it calls itself).
- **Blender** (GPL-2.0-or-later) is the reference for parity; Kiln ports some of its algorithms, with notices in
  the files.
- **Image assets** (not included in this repository; all CC0 1.0 from [Poly Haven](https://polyhaven.com/license)):
  - microscope scene (hero, four-engine grid, orbit GIF): [Vintage Microscope](https://polyhaven.com/a/vintage_microscope)
    by Luis José Fernández Rodríguez and the [Studio Small 03](https://polyhaven.com/a/studio_small_03) HDRI by Greg Zaal;
  - product scene: [Wood Floor](https://polyhaven.com/a/wood_floor) by Dimitrios Savva,
    [Painted Plaster Wall](https://polyhaven.com/a/painted_plaster_wall) by Amal Kumar and the
    [Residential Garden](https://polyhaven.com/a/residential_garden) HDRI by Greg Zaal (backplates by Rico Cilliers);
  - character scene: [Ground Grey](https://polyhaven.com/a/ground_grey) by Rob Tuytel.

  Everything else in the gallery (the seamless sweep, the rooms, characters, props, text, logo and cards) was
  modelled procedurally by us. Label font: DejaVu Sans.
- Some tests and measurements also used third-party models from Sketchfab under their own licences; they are not
  included, and the tests that need them skip.

## License

Kiln is **GPL-3.0-or-later** ([LICENSE](LICENSE)). Vendored code keeps its own license: `vendor/jolteon` is MIT,
`vendor/sculta` is GPL-3.0-or-later. Open Image Denoise, when you install it, is Apache-2.0.
