# Plan: Kiln, an open-source, AI-first Blender (full parity)

Name: **Kiln**. Date: 2026-12-19. Version 4 (final check before Phase 0).

A kiln is the oven that bakes shaped clay into finished pottery: agents shape the scene, Kiln bakes it into renders and video.
The command is `kiln` and the scene file is `scene.kiln`. The bare name `kiln` is taken on crates.io,
so packages publish as **`kiln-3d`** (free on crates.io and npm, checked 2026-12-19).

**What v4 changed after the final check:**
- **Every one of Blender's 2,559 operators is mapped to a plan row** (appendix A). The check added 11 missing rows and extended 5 others (marked "v4" in §3).
- **Blender's source code was cloned and measured:** 3.76M lines. 19% is permissively licensed libraries
  (Cycles, Mantaflow, Bullet, libmv…) that Kiln can link directly. This adds a middle "library pack" tier.
- **Performance is now measured on an M6 Mac**, not taken from the engine authors' M1 numbers.
  Blender on the M6 is faster than those baselines, so the expected gains are smaller, and are stated honestly.
- **Found:** our own video pipeline already renders with **fastrender** (a custom GPU renderer), not EEVEE.
  Kiln's big win is iteration speed and agent tokens, not final render speed.
- **Agent tokens are modelled from our real scripts:** about 175k → 24k tokens per short (~7× fewer).
- **Fixed an over-claim:** the Blender bridge reaches every *content* feature, but 22% of Blender's operators are UI-only.

Data files:
- `blender-5.3.1-inventory.json` (not included in this repository): operators, modifiers, nodes, sub-features, source line counts.
- The Blender-side benchmark scripts used for this check are not included in this repository.

---

## 0. Key ideas

1. **Blender is open source (GPL-2.0-or-later).** That means:
   - with Kiln under GPL-3, we can legally port its code;
   - headless Blender can act as the **reference ("oracle")**: render the same scene in both and compare the pixels.
2. **Most of a lightweight Rust engine already exists:** the `wrong-nebula` family
   (Sculta, Hullyeah, BoneDry, Jolteon), each about 1–2 MB, headless, with a CLI, WASM build and MCP server.
3. **Three backend tiers, so every feature works from the start:**
   - **Native Rust** where it exists: fastest and smallest.
   - **Library packs:** Blender's own permissively licensed engines (Cycles, Mantaflow, Bullet, libmv…), linked directly. They give Blender-identical results without Blender's app or Python.
   - **`bpy` bridge:** one warm headless Blender process for everything else.

   Features move up the tiers over time.

   **Blender is optional.** Kiln installs and runs as one binary with no Blender: modelling, rigging, animation, fast and path-traced rendering, glTF/FBX/OBJ/USD I/O, and reading `.blend` files (through Jolteon). The library packs are linked in and need no Blender either.
   - If Blender is installed, Kiln finds it and unlocks the bridge features that aren't native yet: at first, 18 of the 57 feature areas.
   - Without Blender, those features report "needs Blender or a pack" instead of failing silently.
   - The bridge is needed less with every phase, and by about 12–18 months no content feature needs it.
   - Developers still use Blender for the parity tests.
4. **Plugins for everyone:** custom scripts, nodes, importers, shaders and MCP tools install with one command.
5. **AI-first:** a small text scene language, a published grammar, text feedback instead of screenshots,
   millisecond startup and few tool calls (§6).

---

## 1. What Blender actually has (read from headless Blender 5.3.1 on an M6 Mac)

| Area | Count | Detail |
|---|---:|---|
| Operators (every action) | **2,559** in 78 groups | 2,006 content + 553 UI-only (appendix A) |
| API types (RNA structs) | **4,113** | the full data model |
| Interaction modes / editor types | 27 / 20 | edit, pose, sculpt, paint… / 3D view, node, sequencer, clip, graph… |
| Modifiers | **83** | 30 generate, 17 deform, 26 Grease Pencil / Line Art, 10 physics |
| Constraints | **29** | IK, spline IK, track to, child of, follow path, camera/object solver… |
| Object types | **16** | mesh, curve, NURBS surface, metaball, text, hair curves, point cloud, volume, grease pencil, armature, lattice, empty, light, light probe, camera, speaker |
| Node types | **587** | shader 108, **geometry 292**, compositor 92, function 57, texture 38 |
| Render engines | 4 | EEVEE, Cycles, Workbench, Hydra Storm |
| Cameras | 4 types + 7 panoramic | perspective, orthographic, panoramic (equirectangular, fisheye ×3, mirror ball, cubemap face, cylindrical), custom |
| Lights / light probes | 4 / 3 | point, sun, spot, area / sphere, plane, volume |
| Render passes | 30+ | combined, diffuse/glossy/emit, AO, shadow, mist, normal, position, cryptomatte ×4, volume, bloom, shadow catcher… |
| Output formats | 16 image, 10 video containers, 17 video codecs, 9 audio codecs | PNG, JPEG, EXR, multilayer EXR, AVIF, WebP, TIFF, HDR, DPX… / MP4, MKV, MOV, WebM… / H.264, H.265, AV1, ProRes, DNxHD… / AAC, Opus, FLAC… |
| Animation | 13 interpolations, 4 easings, 9 F-curve modifiers, 5 driver types | NLA, actions, pose library, markers, shape keys |
| Physics | 14 force fields, 5 shapes; particles (2 types, 6 render types, 5 physics types incl. boids + SPH); rigid body (8 constraints, 8 shapes); cloth, soft body, fluid, dynamic paint, ocean | |
| Video editor | 24 strip types, 11 strip modifiers (including audio EQ, pitch, echo) | 116 ops |
| Grease Pencil | 124 + 7 ops, 26 modifiers, 9 shader FX | |
| Import / export | 24 ops | glTF, FBX, OBJ, USD, Alembic, STL, PLY, SVG, PDF, BVH, OTIO, SPZ (Gaussian splats) |
| Bundled add-ons | 14 | Rigify, Node Wrangler, pose library, glTF, FBX, BVH, SVG, UV layout, VR, Hydra; MPFB (installed by us) |

**New in Blender 5.0–5.3** (release notes):
- **5.0:** ACES 1.3/2.0 colour management, video editing upgrades.
- **5.1:** EEVEE Raycast node, Gaussian F-curve smoothing.
- **5.2 LTS:** XPBD cloth/hair in Geometry Nodes, Cycles texture cache (up to −80% memory).
- **5.3 (Nov 2026):**
  - native Gaussian splats, DLSS viewport denoiser;
  - EEVEE Material Lighting (NPR) nodes and panoramic cameras;
  - Cycles glass dispersion and anisotropy;
  - projects, and asset libraries as extensions;
  - LoopTools built in, Quad Sphere primitive;
  - Grease Pencil Carver tool;
  - video editor ripple editing, blade tool and OTIO;
  - Markdown Comment node; Vulkan by default on Windows/Linux.

All of these are in §3.

**What our own pipeline uses** (8 short films):
- **Scene build:** a three.js/Chromium export, then a Blender build script (`scene.py`, 44–67 KB per short), then a state dump, then **fastrender** (our own OpenGL renderer that copies the EEVEE look), then ffmpeg.
- **Blender features:** toon materials (emission, transparent, mix, image textures, math/bump/noise), **solidify inverted-hull ink**, subsurf, bevel, boolean, fluid, geometry nodes, keyframes, and Standard view at exposure 0.45.
- **Engines:** Workbench is used for QA proxies; EEVEE is the fallback.
- **Characters** are 2D cards in 3D sets. MPFB appears in only one test script, so the 3D character kit is lower priority.

---

## 2. Blender's source code (v5.3.1, cloned on an M6 Mac)

**3,763,394 lines of code** (non-blank C/C++/Python/GLSL; tests, translations, libs and docs excluded).

| Part | Lines | Share | What it means for Kiln |
|---|---:|---:|---|
| Core engine code (GPL) | 1,513,290 | 40% | kernel, BMesh, modifiers, Geometry Nodes, EEVEE/Workbench drawing, GPU, compositor, sequencer, animation, depsgraph, file I/O. **Port or rewrite in Rust** (we're allowed to port, since Kiln is GPL-3) |
| UI, editors, windowing | 890,885 | 24% | editors 699k lines alone. **Agents don't need it**; Kiln's viewer/editor replaces it later |
| Permissive third-party libraries | 732,406 | 19% | **reusable as-is**: Cycles (200k, Apache-2.0), Bullet (121k, zlib), QuadriFlow (100k, MIT), Audaspace (74k, Apache-2.0), Mantaflow (65k, Apache-2.0), ufbx (33k, MIT), libmv (25k, MIT)… |
| Python + RNA API layer | 330,495 | 9% | **replaced** by the Kiln language and plugin API |
| Dev tools and test libraries | 184,549 | 5% | not needed |
| Bundled add-ons | 111,769 | 3% | replaced by packs/plugins (§4) |

External libraries Blender links (from `release/license/license.md`):
- OpenVDB (MPL-2.0), OpenSubdiv and USD (TOST-1.0).
- OpenImageDenoise, Embree, Manifold (booleans) and Audaspace (Apache-2.0).
- OpenColorIO (BSD-3), Ceres (BSD-3), Eigen (MPL-2.0).

**Conclusions:**
- **Full parity without a Blender process is reachable sooner** than a pure rewrite would be: link the permissive engines as optional packs, and port only the GPL core we need.
- **Everything in native Rust is a multi-year job** (about 1.5M lines of core). It is optional, because the packs can stay.
- **A full GUI like Blender's** (0.9M lines) is the last and least important part for agents.

---

## 3. Full feature matrix: Blender → Kiln

Legend:
- **N** = a native Rust engine has it now.
- **P** = partial.
- **L** = library pack (Blender's own permissive engine, linked directly).
- **B** = `bpy` bridge from day one.
- **★** = our shorts use it.
- **v4** = row added by the final check.

Phases refer to §8.

| Blender area | Features | Today | How Kiln gets it | Phase |
|---|---|---|---|---|
| **Mesh modeling** ★ | primitives (incl. 5.3 Quad Sphere), extrude, bevel, loop cut, inset, bridge, knife, booleans (Manifold), mirror, array, screw, solidify, subsurf, remesh, decimate, weld, wireframe, skin | N/P | Sculta + Hullyeah; missing modifiers ported | 1–2 |
| **Edit-mode ops** | 171 `mesh.*` ops; LoopTools built in (5.3) | B | port BMesh (GPL) to the Kiln mesh kernel | 3 |
| **Curves / text / NURBS** | Bezier, NURBS curves and surfaces, 3D text, curve-to-mesh | P/B | `truck`/`monstertruck` (Apache-2.0) | 3 |
| **Metaballs, lattice** | mball, lattice deform | B | marching cubes, lattice deform | 4 |
| **Geometry Nodes** ★ | 292 nodes: fields, instancing, points, curves, volumes/grids, lists, closures/bundles, gizmos, simulation / repeat / for-each zones, bake | B | Kiln node graph (text); port nodes in order of use | 2–5 |
| **Sculpting** | 39 ops: dyntopo, multires, masks, face sets, trims, filters; curves sculpt (5.3 Cut Curves) | B | sculpt as text ops + GPU brush kernels | 5 |
| **UV** ★ | unwrap, smart project, pack, 55 UV ops | N | Sculta LSCM, Hullyeah pack | 2 |
| **Texture / vertex / weight paint** | 55 paint ops, brushes, palettes | P/B | GPU paint kernels; AI texture plugin | 5 |
| **Materials** ★ | 108 shader nodes; 12 legacy procedural textures (v4); OSL custom shaders (v4) | P | compile node graphs to WGSL; OSL via the Cycles pack | 2–3 |
| **NPR / toon / outlines** ★ | inverted-hull ink, Line Art, Freestyle, Workbench, 5.3 Material Lighting nodes, 5.1 Raycast node (v4) | P | toon + line passes in Jolteon, matched to fastrender's look | 2 |
| **Rigging** ★ | armatures, 29 constraints, IK / spline IK, Rigify, weight paint | N/P | BoneDry + metarig pack | 2 |
| **Characters** | MPFB human generator | B | character kit (lower priority: our shorts use 2D cards) | 3 |
| **Animation** ★ | keyframes on any property, 13 interpolations + easings, 9 F-curve modifiers, 5 driver types, NLA, actions, pose library, markers, motion paths (v4 detail) | P | Kiln timeline | 2 |
| **Facial / lip-sync** | shape keys | N | BoneDry `lip_sync`, `blink_cycle` | 1 |
| **Rigid body, cloth, hair** | 8 constraint types, 8 shapes; 5.2 XPBD cloth/hair | N + L | BoneDry XPBD; Bullet pack for exact parity | 1–3 |
| **Soft body** | soft body | B | XPBD soft body | 4 |
| **Fluid / smoke / fire** ★ | Mantaflow domain / flow / effector | L/B | **Mantaflow pack (Apache-2.0)** first, then native GPU FLIP + smoke | 3 / 4 |
| **Particles** | emitter/hair; 6 render types; Newtonian/keyed/boids/SPH; 14 force fields, 5 shapes | B | GPU particles + fields | 3 |
| **Ocean, dynamic paint** | ocean modifier, dynamic paint | B | FFT ocean; paint as a texture op | 5 |
| **Volumes** | VDB, mesh↔volume, volume displace | L/B | OpenVDB pack (MPL-2.0); native sparse grids | 4 |
| **Point clouds, Gaussian splats** | point clouds, SPZ import, splats in all engines (5.3) | B | native splat rendering in Jolteon | 5 |
| **Realtime render** ★ | EEVEE | N | Jolteon realtime/fast | 1 |
| **Path tracing** | Cycles (incl. 5.3 dispersion, anisotropy) | N + L | Jolteon `pt`; **Cycles pack (Apache-2.0)** for exact parity (proven in Phase 0: SSIM ≥ 0.9994 vs Blender Cycles) | 1 / 3 |
| **Cameras** (v4) | perspective, orthographic, 7 panoramic, custom; DOF; motion blur | P | perspective + DOF now; the rest native | 2–3 |
| **Lights** (v4) | 4 light types, 3 probe types, light + shadow linking, shadow catcher, holdout | P | Jolteon + additions | 2–3 |
| **Render passes** (v4) | 30+ passes, cryptomatte, AOVs, view layers, mist, multilayer EXR | B | native passes | 3 |
| **Colour management** ★ (v4) | Standard / AgX / Filmic, ACES 1.3/2.0, OCIO, exposure, looks | P | Standard + AgX + exposure native (phase 2); OCIO pack (BSD-3) | 2–3 |
| **Output formats** ★ (v4) | 16 image formats, 10 containers, 17 video codecs, 9 audio codecs | P | PNG/EXR + ffmpeg (VideoToolbox on Mac, NVENC on Linux/NVIDIA) | 2–3 |
| **Baking** (v4) | Cycles bake types, GN bake, physics cache | P/L | Hullyeah bake; Cycles pack | 3–4 |
| **Compositor** ★ | 92 nodes (glare, blur, colour balance, keying, denoise, cryptomatte, Kuwahara…) | B | GPU compositor (WGSL); phase 2 does our glow/curves first | 2–3 |
| **Video editor** ★ | 116 ops, 24 strip types, 11 strip modifiers, 5.3 ripple/blade/OTIO | B | Kiln sequencer + ffmpeg | 2 |
| **Audio** (v4) | mixdown, strip audio effects, 3D speakers | B | Audaspace pack (Apache-2.0) or native mix | 2 / 4 |
| **Grease Pencil** | 131 ops, 26 modifiers, 9 shader FX (v4), 5.3 Carver | B | 2D stroke layer (BoneDry has 2D rigs) | 5 |
| **Motion tracking / masks** | 92 clip + 40 mask ops | L/B | **libmv (MIT) + Ceres (BSD-3) pack** | 4 |
| **Assets and projects** | asset browser, pose library, 5.3 projects, asset libraries as extensions | B | Kiln projects + asset library with text search | 1–3 |
| **Data management** (v4) | link/append, library overrides, data-block users/purge, undo, scenes/view layers/collections | P | imports between `.kiln` files, git versioning, transactions | 1–3 |
| **Import / export** | glTF, FBX, OBJ, STL, PLY, USD, Alembic, SVG, PDF, BVH, OTIO, SPZ, .blend | P | native + ufbx (MIT) for FBX; Jolteon reads .blend | 3–4 |
| **Scripting** | Python, add-ons, text editor, console, OSL | — | plugin system (§5) | 1–2 |
| **Distributed rendering** (v4) | Cycles network rendering (5.3) | — | split frame ranges across machines | 3 |
| **Stereo / multi-view** (v4) | stereo 3D rendering | B | native | 5 |
| **Hydra / USD render delegates** (v4) | Hydra Storm | B | plugin, if ever needed | — |
| **UI / editors** | 20 editor types, 27 modes, 553 UI operators | — | viewer (phase 1), full editor (phase 6) | 1 / 6 |
| **VR** | VR scene preview | B | plugin | 6 |

**Coverage:**
- **Content operators:** 2,006 of 2,559 (78%), all mapped above. They're reachable headless through the bridge from phase 1. Interactive tools (knife, brush strokes) become text operations.
- **UI-only operators:** 553 (22%), such as window, outliner, file browser and preferences actions. They don't apply to agents; Kiln's viewer and editor give humans their own versions.
- **Native today:** about a quarter of content features. Library packs add path tracing, fluids, rigid body, tracking, FBX, volumes and colour management at Blender quality, without Blender.

### Popular add-ons → built-in packs

| Add-on | Kiln |
|---|---|
| **Rigify**, Auto-Rig Pro | BoneDry biped/quadruped + metarig pack |
| **MPFB** | character kit pack |
| Node Wrangler | not needed: agents write node graphs as text |
| Hard Ops / BoxCutter, Bool Tool | Sculta booleans + semantic selectors |
| MACHIN3tools, LoopTools (built into 5.3) | edit-ops pack |
| RetopoFlow / UVPackmaster | Hullyeah retopology / packing |
| FLIP Fluids | Mantaflow pack, then native GPU fluids |
| BlenderKit / asset libraries | asset library + plugin registry |
| Sapling tree, ANT landscape, Extra Objects, Archimesh | generator packs (RootCause for worlds) |
| Cell Fracture, Molecular | effects pack |
| Animation Nodes, Sverchok | built into the Kiln node graph |
| Blender MCP | not needed: Kiln is AI-native |

---

## 4. Library packs (new tier)

Optional downloads, so the core stays about 10 MB. Each gives Blender-identical results for its area:

| Pack | Library (license) | Gives |
|---|---|---|
| `kiln-pack-cycles` | Cycles (Apache-2.0) | exact path tracing, OSL, bakes, passes |
| `kiln-pack-mantaflow` | Mantaflow (Apache-2.0) | liquids, smoke, fire |
| `kiln-pack-bullet` | Bullet (zlib) | rigid-body parity |
| `kiln-pack-tracking` | libmv (MIT) + Ceres (BSD-3) | camera / object tracking |
| `kiln-pack-vdb` | OpenVDB (MPL-2.0) | volumes |
| `kiln-pack-color` | OpenColorIO (BSD-3) | ACES / OCIO |
| `kiln-pack-io` | ufbx (MIT), USD (TOST), Alembic | FBX, USD, Alembic |
| `kiln-pack-audio` | Audaspace (Apache-2.0) | 3D audio, mixdown |
| `kiln-pack-denoise` | OpenImageDenoise (Apache-2.0) | denoising |

These are C++ libraries, linked into Rust through FFI. They add size and build steps, so they stay optional.

---

## 5. Plug-and-play plugins and custom scripts

```
kiln plugin add github.com/someone/kiln-tree-gen   # install
kiln plugin new my-tool --lang python|rust|js       # scaffold
kiln plugin list / remove / update
```

**Plugin types:** operations, node types, modifiers, importers/exporters, render passes and shaders (WGSL), compositor nodes, physics solvers, generators, viewer panels, MCP tools, library packs.

| Level | Language | Typical use | Safety |
|---|---|---|---|
| **Macros** | Kiln scene language | reusable recipes (`def lamp(h) = cyl… \| bevel…`) | pure, no I/O |
| **Scripts** | **Python** (a `kiln` package with a Blender-style API), Lua/Rhai | custom tools, generators, batch jobs | separate process, stable API |
| **Native** | anything that compiles to **WASM** (Rust, C/C++, Go, Zig…) | heavy kernels | sandboxed; file/network access only if declared |

- **Manifest (`kiln-plugin.toml`):** name, version, operations + grammar fragment, MCP schema, permissions, minimum Kiln version. Kiln merges the grammar into the spec automatically, so **agents can use a new plugin at once**.
- **Hot reload.**
- **A `bpy` shim** runs simple existing Blender scripts; anything unsupported goes to the bridge.
- **A Git-based registry** with CI (tests + agent evals) before a plugin is listed.

---

## 6. AI-first design

| Rule | Why it helps agents |
|---|---|
| One text scene file (`scene.kiln`), git-diffable | agents edit text; humans review diffs |
| Grammar exported as GBNF | constrained decoding, so no syntax errors |
| Semantic selectors (`top_rim`, `hero.face`), not vertex indices | no fragile index guessing |
| A **standard library of parts** (rooms, desks, lamps, cars, toon materials, ink) | removes the ~61% of each short's script that is copied helper code today (§10) |
| Small progressive spec (~1k-token core; packs load on demand) | low cost per call |
| ≤6 MCP tools, fused `eval + render + inspect` | 1 turn instead of ~6 |
| Text feedback: sizes, contacts, framing, exposure, occlusion as numbers | no screenshot needed for correctness |
| Lint + render oracle: 0 tokens when clean | self-correcting loop |
| Transactions, snapshots, undo; deterministic output; content-hash cache | safe, repeatable, reruns only what changed |
| Millisecond startup | hundreds of tries per task |
| Every GUI action recorded as text | human edits stay readable by agents |
| Agent eval suite (pass rate, tokens, turns) in CI | measured, not guessed |

---

## 7. Architecture

```
       agents (Claude / any MCP client)               humans
                  │                                     │
        kiln MCP / CLI / Python API  ◄──────────  kiln viewer → editor (wgpu, WASM)
                  │
   scene.kiln → Kiln core: parser, scene IR (source of truth), node graph,
                timeline, transactions, cache, plugin host, router
                  │
   ┌──────────────┼─────────────────────────┬──────────────────────┐
 Tier 1: native Rust                Tier 2: library packs      Tier 3: bpy bridge
 Sculta · Hullyeah · BoneDry ·      Cycles · Mantaflow ·       one warm headless
 Jolteon · Kiln FX/compositor/      Bullet · libmv · OpenVDB · Blender process
 sequencer · plugins                OCIO · ufbx · Audaspace
```

- **Routing:** each operation uses the fastest tier that has it. `kiln doctor` lists which tier every feature uses.
- **Scene state:**
  - Kiln's scene IR is the single source of truth.
  - The bridge *compiles* the IR into a `bpy` script, runs the operation, and reads the results back as USD/glTF plus attributes.
  - Data that can't round-trip (for example an unported Geometry Nodes tree) runs as a whole *stage* inside Blender.
  - The same IR→`bpy` compiler powers the parity tests.
- **Parity tests:** the same scene runs in Blender and in Kiln, and the geometry and images are compared (SSIM). A feature counts as native only when it passes.
- **Hardware:** wgpu gives Metal (Mac), Vulkan (Linux, NVIDIA) and WebGPU (browser).

### 7.1 Render modes (2026-12-19)

Fast mode must also match Blender (2026-12-20): its `final` tier is held to ≥ 0.98 vs EEVEE. Users get three modes. Final renders must match Blender, and this is verified by measurement, not claimed.

| Mode | Engine | For | Bar (SSIM vs Blender, same scene and frames) |
|---|---|---|---|
| **Fast** | Kiln renderer (patched Jolteon, raster + ray query) | previews, drafts, quick agent checks, fast finals | **two tiers (2026-12-20):** `preview` ≤ 33 ms/frame at 1080p, aiming for ≥ 0.95 vs EEVEE; `final` (accumulated samples) **≥ 0.98 vs EEVEE on every scene and ≥ 4× faster than EEVEE** |
| **Path traced** | Jolteon pt | good-quality finals without Blender | ≥ 0.95 vs Blender Cycles |
| **Blender-identical** | Cycles via its library pack (Phase 3), or EEVEE/Cycles through the bridge until then | final renders that must look exactly like Blender | ≥ 0.98 vs Blender's own render |

- **Picking a mode:** `render(mode=fast|pt|blender)`. The default for finals is `blender` until Jolteon pt passes its bar on the scene types in use.
- **Mode labels:** every render reports which mode and engine produced it, so a fast preview is never mistaken for a final.

---

## 8. Phases and timeline

| Phase | Goal | Effort |
|---|---|---|
| **0. Verify** | build the 4 engines on an M6 Mac; run **the same benchmark scenes measured on Blender in §9**; port one short (short 9, 44.6 KB) and compare image (SSIM vs fastrender), speed, RAM and script size | 3–4 days |
| **1. Core + bridge + plugins + viewer** | language, scene IR, MCP/CLI, router, IR→bpy bridge (all content operators), plugin host, standard parts library, viewer | 4–6 weeks |
| **2. Generic videos, native** ★ | timeline, shaders→WGSL, toon/ink/Line Art/Workbench, glow/curves compositing, Standard/AgX + exposure, PNG/MP4 output, sequencer + audio mix, Geometry Nodes basics, rigs | 6–8 weeks |
| **3. Studio + first packs** | Cycles, Bullet, ufbx, OCIO packs; cameras, lights, passes; particles; compositor; NURBS; edit ops; assets; render farm | 10–12 weeks |
| **4. Simulation** | Mantaflow pack, then native GPU fluids; soft body; OpenVDB volumes; metaballs; tracking pack; 3D audio | 10–12 weeks |
| **5. Artist tools** | sculpting, painting, Grease Pencil + FX, ocean, splats, stereo, the rest of Geometry Nodes | 12–16 weeks |
| **6. Full editor + VR** | Blender-class interactive GUI | 6+ months |

Rough totals, with agent-heavy development and us reviewing:
- **Every content feature usable by agents** (through the bridge): about 2 months.
- **Our shorts fully native, no Blender:** about 4 months.
- **No Blender process for any content feature** (native + packs): about 12–18 months.
- **Everything rewritten in pure Rust:** multi-year (about 1.5M lines of core). Optional, because the packs can stay.
- **Full GUI parity:** 2+ years. Optional for agents.

---

## 9. Performance, memory and CPU

### Measured on an M6 Mac (Blender 5.3.1, GPU only, 2026-12-19)

| Test | Cold (new process) | Warm (inside a running Blender) | Peak RAM |
|---|---:|---:|---:|
| Start Blender, empty scene | 0.46 s | — | 238 MB |
| Model a flange (5 booleans, material) + export GLB | 0.65 s | 0.19 s (model 160 ms + export 33 ms) | 267 MB |
| EEVEE still, 1024² | 1.1 s | 0.41–0.50 s | 460 MB (flange had no material in this run; script fixed 2026-12-19) |
| Cycles on Metal GPU, 512², 32 samples, denoised | 6.6 s | **1.72 s/frame** (first 2.6 s) | 1.58 GB |
| Workbench, 1080×1920 shorts-like scene (60 props, ink, image cards, 3 lights, DOF) | — | **77 ms/frame** (first 260 ms) | 620 MB |
| EEVEE, same scene, 16 samples | — | **353 ms/frame** (first 1.3 s), so a 60 s short takes about 10.6 min | 614 MB |

**Our production today** (Linux, RTX 3050 Laptop GPU, fastrender OpenGL):
- **Final render:** 38–156 s per ~60 s short, about **20–35 ms/frame** typically (88 ms at worst). On top of that, about 1 min of Blender build + export + state dump.
- **Full QA gate:** about 15 min. **Re-checking a few frames:** about 4 min.

**Correction:** the engine READMEs compared themselves with Blender on an M1, and Jolteon's path-tracing comparison used Cycles on the **CPU**. Blender on our M6, on the GPU, is 2–5× faster than those baselines, so the real gains are smaller than the README headlines.

### Expected with Kiln (realistic; Phase 0 confirms)

| Area | Today | Kiln | Gain | Basis |
|---|---|---|---|---|
| Start + model + export | 0.65 s cold / 0.19 s warm | ~15 ms | ~40× cold, ~13× warm | Sculta's figure vs our measurement |
| Rig + animate a clip | ~0.5–0.8 s (mostly startup) | ~20 ms | ~20× | BoneDry's figure; not yet measured on the M6 |
| Preview still 1024² | 1.1 s | ~0.35 s | ~3× | Jolteon's figure (M1) |
| Path trace 512², 32 samples, both on GPU | 1.72 s | ~0.4–0.7 s | ~2.5–4× | Jolteon Metal (M1) |
| **Final render per frame, our shorts** | EEVEE 353 ms, fastrender 20–35 ms | **≤ 33 ms target** | ~10× vs EEVEE, about equal to fastrender | target |
| **Whole 60 s short, final** | EEVEE ~10.6 min; fastrender 0.6–2.6 min + 1 min dump | **~1–1.5 min** | ~7–10× vs EEVEE, ~1.5–2× vs today (no dump step) | target |
| **Agent loop: re-check a few frames** | ~4 min | **~10 s** | **~20×** | no Blender build/dump; changed frames only |
| **Full QA gate** | ~15 min | **~1–2 min** | **~8–15×** | |
| Peak RAM per job | 240–620 MB (Cycles 1.6 GB) | ~50–300 MB | ~2–10× less | engine figures |
| CPU | Blender build/dump on the CPU | CPU mostly idle; the GPU renders; no CPU-render fallback | | |
| Install | Blender 953 MB + Chromium + Python/moderngl + Node | ~10 MB core (+ optional packs) | ~100× smaller | |

**Where the big win is:** the agent's edit → check loop (~20×) and tokens (§10).
fastrender already made final renders fast, so Kiln roughly matches it there. Kiln does it in one tool, on both macOS and Linux.

---

## 10. Agent tokens

**Measured from our 8 shorts:**
- **Script size:** each `scene.py` is 44.6–67.1 KB (mean 52.2 KB), about 15–17k tokens. The token figure is an estimate at ~3–3.5 characters per token.
- **Copied code:** 61% of each script is helper code copied between shorts; the unique part is about 20 KB (~6k tokens).
- **Screenshot cost:** on current Claude models, one image costs `ceil(w/28) × ceil(h/28)` tokens, capped at 4,784. One 1080×1920 still is **2,691 tokens**; a 1024² still is 1,369.
- **Text check cost:** a text render check (Jolteon oracle) is about 95 tokens; lint costs 0 when clean.
- **Engine authors' tests:** Sculta reports 3.5× fewer output tokens (up to 15.5×) and median MCP turns of 6 → 1. BoneDry reports 9× fewer script tokens.

**Model per short.** Assumptions: the scene is written once, there are 5 edit rounds that re-read it, and 3 visual QA gates.

| Item | Today (Blender) | Kiln |
|---|---:|---:|
| Write the scene | ~16k | ~1.5k (standard parts library + denser language) |
| 5 edit rounds (re-reading the scene) | ~80k | ~7.5k |
| 3 QA gates (8-still grid + 8 full stills each) | ~79k | ~15k (text checks for correctness + 1 contact sheet for taste) |
| **Total per short** | **~175k tokens** | **~24k tokens** |

That's **~7× fewer tokens** (estimated range 4–10×), plus fewer turns, so agents also finish faster.
These are modelled figures; phase 1's eval suite measures them on real shorts.

### 10.1 Token efficiency without any drop in quality (2026-12-19)

Most wasted tokens come from four things:
- **Re-reading:** the same file, scene or log read again.
- **Polling:** turns spent waiting on a long job.
- **Cache misses:** a changed prefix, or a pause longer than the cache lifetime.
- **Subagents:** each one starts cold, re-pays its system prompt and re-reads what the parent already knew.

Kiln designs these out. Every saving must pass the agent test (§14) with the same output quality: same task success, same SSIM against the reference frames.

| Waste | Kiln rule |
|---|---|
| Re-reading the scene | Every read returns a revision id. Reading an object that hasn't changed returns `unchanged @rev N` (a few tokens). Edits return a diff, never the whole scene. |
| Re-reading history after compaction | One compact **plan/state file** per project (`PROJECT.kiln.md`: goal, decisions, current state, open issues). The agent reads it, not old turns. Kiln updates it on every commit. |
| Big outputs | Tool results are capped and paged (`more` cursor). Logs are summarised as counts plus the first error. Selectors keep reads narrow. |
| Polling long jobs | Renders and bakes are async jobs with one blocking `wait(job)` call. It returns when the job is done, or at a time limit, with a short summary. Zero polling turns. |
| Screenshots | Text checks first (bbox, overlaps, coverage, histogram, ~95 tokens). Images are sized to the token grid and only taken when asked; crops are used for detail. |
| Prompt-cache misses | A frozen, ordered tool list (≤ 6 tools) with no timestamps or ids in descriptions. Changes are appended, never edited into history. Long-running agents use the 1-hour cache. |
| Subagents | They share one Kiln server and scene cache. A subagent gets a scene handle plus the state file, not the parent's history. Skills and docs load on demand, not in every prompt. |
| Retries | Errors are short and structured, with the fix hint and the valid options, so one retry is enough. |

**Measured in Phase 0 and every later eval:**
- tokens per task;
- cache-read share (`cache_read_input_tokens` / input);
- re-reads per task;
- polls per job;
- tool calls;
- task success and SSIM.

---

## 11. Language and license

- **Rust** for the core and engines; **WGSL** for GPU shaders. Library packs use C++ through FFI.
- **Rattle** (Anthropic, 2026-12-17): a research preview that runs only on x86-64 Linux, with no graphics or macOS support. It isn't used; its Rust-style syntax keeps a later move possible.
- **License: GPL-3.0-or-later.**
  - Sculta required it when this was decided (GPL-3). It is MIT since 0.6.0.
  - It allows porting Blender code (GPL-2.0-or-later).
  - The packs' licenses (Apache-2.0, MIT, BSD, zlib, MPL-2.0) are compatible with GPL-3.
  - Whether plugins must be GPL needs a legal check before launch.

## 12. Risks

| Risk | Mitigation |
|---|---|
| Upstream engines are new, single-author, may go quiet | pin + vendor; fork if needed |
| Real gains smaller than engine claims (already seen: Blender on the M6 beats their M1 baselines) | phase 0 measures on our hardware and scenes; the plan relies on iteration and token wins, not render headlines |
| Bridge round-trip loses data | scene IR is the source of truth; stage-level fallback; parity tests |
| Scope (2,559 operators, 3.76M lines) | bridge first; packs for big engines; native by usage |
| Packs add C++ build complexity and size | optional downloads; prebuilt for macOS arm64 + Linux x86-64 |
| Toon look must match fastrender/EEVEE | SSIM tests against our current renders |
| Plugin security | WASM sandbox, declared permissions, CI-checked registry |
| the test Mac has 16 GB RAM | native path is small; at most 2 bridge processes at once |

## 13. Where things run

- **macOS (Metal):** an M6 Mac with Blender 5.3.1 for builds, tests and parity renders. The Blender 5.3.1
  source is used for reference and porting.
- **Linux (Vulkan):** a laptop RTX 3050 (4 GB) box runs Linux/Vulkan tests and benchmarks; our shorts render there today.

## 14. Next step: Phase 0

> **Phase 1 result (2026-12-21): CLOSED.** On the agent test, Kiln beats Claude writing Blender Python on tokens (4.5× fewer), calls, time, failures and cost (4.2× cheaper), with blind-judged quality inside the judge noise. Numbers and method: [RESULTS.md](RESULTS.md).
>
> **Phase 0 result (2026-12-19): conditional GO.** Every measured bar passed except agent use, which Phase 1 then closed.

### Phase 0 plan (kept for reference) (3–4 days, from 2026-12-19)

Phase 0 runs on a Linux box (RTX 3050 Laptop GPU, Vulkan/CUDA/OptiX): one work stream per engine pair and one for the Blender/fastrender baseline.

1. Build Sculta, Hullyeah, BoneDry and Jolteon (release builds, Vulkan on the NVIDIA GPU).
2. Run the §9 benchmark scenes through them (a Blender-side bench, not included here), so the comparison is like-for-like.
3. Port one short (short 9) to the engines. Compare it with fastrender on image (SSIM), speed, RAM and script size/tokens.
4. Go/no-go report. If the engines fall short, the bridge and packs still deliver the features while we fix or replace an engine.

**Go/no-go bars (2026-12-19).** Kiln is judged on being fast and easy to use for any video anyone makes, not on copying Blender, and it must still reach every Blender feature people use (the 3 tiers in §7).

| Check | Pass |
|---|---|
| Fast mode (fastrender-class, any scene) | ≤ 33 ms/frame at 1920×1080 on the RTX 3050, on each generic scene |
| Agent use | Claude makes the same 4 short videos via Blender scripts and via the engines' MCP/CLI; the engine path needs clearly fewer tokens, tool calls and minutes, with no more failures |
| Multi-scene video | a 3-shot video (sequencer-style cuts) renders in one go, with no stall at the cuts |
| Several renders at once | 3 renders run together without freezing the machine (responsiveness probe) or running out of the 4 GB VRAM |
| Blender-identical mode (bridge in Phase 0) | SSIM ≥ 0.98 vs Blender's own EEVEE and Cycles frames, on every scene |
| Jolteon path tracer | SSIM ≥ 0.95 vs Blender Cycles, on every scene it supports |
| Fast mode quality | SSIM vs EEVEE reported, not a gate |
| Cycles library pack | standalone Cycles (Apache-2.0), built with a 2 h cap: SSIM ≥ 0.98 vs Blender Cycles on the same frames; if the build doesn't finish in 2 h, report why. **Result: PASS.** SSIM ≥ 0.9994 on 9/9 frames (product, motion, character). Built in 199 s; 9.3 MB binary; reuses Blender 5.3.1's precompiled OptiX/CUDA kernels (no nvcc); 3 small patches; same speed as Blender. Not yet tested: compositor, hair, volumes, OSL, subdivision, motion blur |
| Feature coverage | every engine feature claim checked against code/tests and mapped to §3's rows; gaps go to library packs or the bridge |
| GPU | NVIDIA GPU only, no CPU fallback; if Jolteon can't reach it, fix the driver setup |

**Generic test scenes** (built in Blender 5.3.1, exported to GLB plus `extras.json` for what glTF can't carry):

| Scene | What it covers |
|---|---|
| `product_pbr` | room, brushed metal, glass, plastic, image texture, HDRI, area + sun light, DOF dolly |
| `character_anim` | primitive humanoid, ~15–20 bone armature, walk cycle, mouth/blink shape keys, follow camera |
| `motion_graphics` | extruded bevelled 3D text, logo, alpha image cards, emission + compositor glow |
| `toon_npr` | toon ramp shading, inverted-hull outlines, Line Art, orbit camera |
| `sequence` | the first three cut together, 180 frames |

Work streams: geometry (Sculta, Hullyeah), rig-render (BoneDry, Jolteon), baseline (Blender + scenes), then port/compare and the agent-use test.

---

## Appendix A: all 78 Blender operator groups mapped (2,559 operators)

| Plan row(s) | Operator groups (count) | Total |
|---|---|---:|
| Modeling, objects, curves, text, metaballs, lattice, points | object 250, mesh 171, curve 51, curves 31, surface 6, font 23, mball 8, lattice 8, geometry 9, pointcloud 7, collection 16, transform 27, camera 2, world 2, material 3, texture 4 | 618 |
| Nodes (shader, geometry, compositor, texture) | node 189 | 189 |
| UV, paint, sculpt, images | uv 55, paint 55, paintcurve 8, brush 11, palette 7, sculpt 39, sculpt_curves 4, image 49 | 228 |
| Rigging and animation | armature 49, pose 51, poselib 9, constraint 18, anim 68, graph 67, nla 39, action 37, marker 11 | 349 |
| Physics and simulation | particle 37, boid 8, rigidbody 13, fluid 14, cloth 1, dpaint 5, ptcache 7 | 85 |
| Rendering and scene | render 16, cycles 3, scene 48 | 67 |
| Video and audio | sequencer 116, sound 7 | 123 |
| Grease Pencil | grease_pencil 124, gpencil 7 | 131 |
| Tracking and masks | clip 92, mask 40 | 132 |
| Assets, projects, I/O, scripting, extensions | asset 22, project 11, import_scene 2, export_scene 2, import_anim 1, export_anim 1, import_curve 1, cachefile 5, script 3, extensions 36 | 84 |
| **Content total** | | **2,006** |
| UI / editors (viewer → editor phases) | wm 122 (its ~24 import/export operators are covered under I/O), outliner 74, view3d 70, screen 44, text 43, ui 41, file 40, preferences 37, console 21, view2d 14, ed 13 (undo → transactions), workspace 8, info 7, spreadsheet 7 (→ `inspect`), buttons 6, uilist 3, gizmogroup 2, text_editor 1 | 553 |
| **All** | 78 groups | **2,559** |
