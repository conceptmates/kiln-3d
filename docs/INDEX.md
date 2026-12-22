# Kiln docs

## Using Kiln
- [README](../README.md): alpha status, quickstart (install, `kiln doctor`, a scene, render, view, Claude Code over MCP), environment variables, credits.
- [CONTRIBUTING.md](../CONTRIBUTING.md): build, test, clippy, pull requests, reporting bugs and render differences.
- [DEV.md](DEV.md): building and testing Kiln, test-only environment variables, GPU suites.
- [CLI.md](CLI.md): every `kiln` command, the features, `kiln render` and `kiln doctor` in detail.
- [PARTS.md](PARTS.md): the standard parts catalog (`kiln parts`, MCP `edit add part=`): parameters, slots, conventions.
- [PLUGINS.md](PLUGINS.md): writing WASM and Python plugins and scripts (`kiln plugin`, MCP `run code=plugin:`).
- [COMP.md](COMP.md): the native GPU compositor (`comp` lines): nodes, keys, API, Blender parity.
- [CODE.md](CODE.md): `code` blocks: Kiln's own language for making, moving and simulating anything in a scene.
- [GEO.md](GEO.md): Geometry Nodes as `geo` lines: recipes (scatter, array, grid, tube), the node catalog, `.blend` import, parity with Blender.
- [PHYSICS.md](PHYSICS.md): rigid bodies and cloth (`physics`, `body`, `cloth`, `joint` lines), `kiln sim`, where the bake happens, checks and limits.
- [CAMERAS.md](CAMERAS.md): lenses and sensors, panoramas, stereo pairs, your own rays, and camera moves (`move` lines).
- [PARTICLES.md](PARTICLES.md): particle systems (`particles`, `force`, `rule` lines), what they can look like, presets, and particles driven by your own code.
- [RIG.md](RIG.md): rigging (`bone`, `pose`, `ik`, `con` lines): armatures, constraints, IK, shape keys, skinning, automatic weights, glTF skins to bones, metarigs, Blender parity.
- [LOOKS.md](LOOKS.md): realistic and toon terms (AO, DOF, toon ramp, outline, ...): job, where in a scene, the `.kiln` line, status; the MCP look presets (`render look=realistic|cinematic|toon|none`).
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
  `kiln-comp` (the GPU compositor), `kiln-rig` (armatures, IK, skinning).
- [LICENSE](../LICENSE): GPL-3.0-or-later.
