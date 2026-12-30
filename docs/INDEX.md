# Kiln docs

## Using Kiln
- [README](../README.md): what Kiln is, in pictures.
- [START.md](START.md): install, first scene, render, connect an agent.
- [kilnfilm.pages.dev](https://kilnfilm.pages.dev): the website, with [a guide from an idea to an MP4](https://kilnfilm.pages.dev/make-a-video-with-ai/). Its source is in [site/](../site/README.md), the logo in [site/static/brand](../site/static/brand).
- For agents: [llms.txt](../llms.txt) (Kiln in one page), the skills [kiln](../skills/kiln/SKILL.md) (the tool) and [kiln-video](../skills/kiln-video/SKILL.md) (a whole film), and [AGENTS.md](../AGENTS.md) for work on Kiln itself.
- [FEATURES.md](FEATURES.md): what works and what doesn't yet.
- [CREDITS.md](CREDITS.md): code and CC0 pictures we use, with names and links. [CREDITS_MOLE.md](CREDITS_MOLE.md): everything in the mole film.
- [CONTRIBUTING.md](../CONTRIBUTING.md): build, test, clippy, pull requests, reporting bugs and render differences.
- [DEV.md](DEV.md): building and testing Kiln, test-only environment variables, GPU suites.
- [CLI.md](CLI.md): every `kiln` command, the video editor, a light file for a game engine, `kiln doctor`, Blender (optional), environment variables.
- [PARTS.md](PARTS.md): the standard parts catalog (`kiln parts`, MCP `edit add part=`): parameters, slots, conventions.
- [PEOPLE.md](PEOPLE.md): people in one line (`add part=person`): body, age, skin, hair, clothes, faces, walking.
- [PLUGINS.md](PLUGINS.md): writing WASM and Python plugins and scripts (`kiln plugin`, MCP `run code=plugin:`).
- [COMP.md](COMP.md): the native GPU compositor (`comp` lines): nodes, keys, API, Blender parity.
- [LAYERS.md](LAYERS.md): picture layers (`render layers=`): depth, normals, colour, light and masks by name as EXR, and in `comp` lines.
- [CODE.md](CODE.md): `code` blocks: Kiln's own language for making, moving and simulating anything in a scene.
- [GEO.md](GEO.md): Geometry Nodes as `geo` lines: recipes (scatter, array, grid, tube), the node catalog, `.blend` import, parity with Blender.
- [PHYSICS.md](PHYSICS.md): rigid bodies and cloth (`physics`, `body`, `cloth`, `joint` lines), `kiln sim`, where the bake happens, checks and limits.
- [CAMERAS.md](CAMERAS.md): lenses and sensors, panoramas, stereo pairs, your own rays, and camera moves (`move` lines).
- [REF.md](REF.md): `kiln ref`: a real film or photo to follow: depth map, camera and colour graph of every shot, and your render against it frame by frame: outlines, lens, depth, colours, film noise; your camera put where the real one stood; an anime or cartoon again in 3D with the same faces (`trace`).
- [TRACK.md](TRACK.md): `kiln track`: the camera and the lens of a real clip, for 3D objects in it.
- [PARTICLES.md](PARTICLES.md): particle systems (`particles`, `force`, `rule` lines), what they can look like, presets, and particles driven by your own code.
- [SMOKE.md](SMOKE.md): smoke and fire (`smoke` lines), the camp fire, `.vdb` files.
- [LIQUID.md](LIQUID.md): water, milk, oil or honey that pours and fills a glass (`liquid` lines).
- [WATER.md](WATER.md): the open sea, big breaking waves and what floats on them (`water`, `wave`, `float` lines): keys, two scenes, how it works, what is missing.
- [RIG.md](RIG.md): rigging (`bone`, `pose`, `ik`, `con` lines): armatures, constraints, IK, shape keys, skinning, automatic weights, glTF skins to bones, metarigs, Blender parity.
- [MATERIALS.md](MATERIALS.md): write a surface look as text (`mat X { ... }`, `shader`): inputs, functions, loops, the starter library, limits.
- [PAINT.md](PAINT.md): strokes, splats and dirt on a mesh, placed by points on the object (`paint` lines).
- [PICTURES.md](PICTURES.md): pictures from a link or a file: surfaces, 360° places, one ordinary photo as a place (`world photo=`), far land.
- [THREEJS.md](THREEJS.md): what three.js offers and the Kiln text that does the same; [THREEJS_EXAMPLES.md](THREEJS_EXAMPLES.md): 12 official examples written again.
- [LOOKS.md](LOOKS.md): realistic and toon terms (AO, DOF, toon ramp, outline, ...): job, where in a scene, the `.kiln` line, status; the MCP look presets (`render look=realistic|cinematic|toon|none`).
- [CHECK.md](CHECK.md): what looks fake in a scene and the line that fixes it (`kiln-check`, MCP `inspect what=realism`), and the look library (`looks/`).
- [VIEWER.md](VIEWER.md): `kiln view`: the live window, headless stills and scripts, controls, the HUD.

## Plans and reports
- [PLAN.md](PLAN.md): the plan of record: Kiln as an open-source, agent-first Blender.
- [RESULTS.md](RESULTS.md): the measured numbers (renderer vs Blender, agent test), with hardware and method.
- [SHORTS.md](SHORTS.md): the 10 shorts measured natively against Blender (SSIM, drops, timings) and what blocks 0.98.

## Vendored code
- [vendor/jolteon/KILN_PATCHES.md](../vendor/jolteon/KILN_PATCHES.md): Kiln's patches to the Jolteon renderer fork.
- [vendor/sculta/KILN_PATCHES.md](../vendor/sculta/KILN_PATCHES.md): Kiln's patches to the Sculta modelling kernel (kiln-parts).

## In the code
- Crate docs (`cargo doc --open`): `kiln-lang` (the `.kiln` language), `kiln-ir` (the scene IR, transactions,
  selectors), `kiln-mcp` (the MCP tools and their replies), `kiln-oracle` (contact, framing and exposure checks),
  `kiln-geo` (Geometry Nodes), `kiln-bridge` (Blender mode), `kiln-render` (the GPU renderer), `kiln-seq` (the video sequencer and audio mix),
  `kiln-comp` (the GPU compositor), `kiln-rig` (armatures, IK, skinning), `kiln-track` (the camera of a real clip).
- [LICENSE](../LICENSE): GPL-3.0-or-later.
