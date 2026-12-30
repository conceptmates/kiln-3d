# Licence texts of ported code

Kiln is GPL-3.0-or-later ([LICENSE](../LICENSE)). These parts are ports of code under other licences; each place names
its source. The texts:

| Text | Used by |
|---|---|
| [Apache-2.0](Apache-2.0.txt) | ports of Blender Cycles (2011-2022 Blender Foundation) in `vendor/jolteon/crates/jolteon-gpu/src/shaders.metal`: the Bevel node (k75), the subsurface random walk (k83), the corrected normal of reflections (k58), the hair (k87), and the textures and maths of material graphs in `kiln_mat.metal` beside it (m01) and `crates/kiln-mat/src/cpu.rs`, and the Vulkan kernels made from these files; the rig layouts in `crates/kiln-parts/src/rigs.rs` (BoneDry, 2026 wrong-nebula, MIT or Apache-2.0) |
| [MIT](MIT-ufbx.txt) | ufbx (2020 Samuli Raivio), the FBX reader linked by `crates/kiln-files` through the crate `ufbx`; MIT is the one of its two licences used here |
| [MIT](MIT-iShape.txt) | i_overlay, i_triangle, i_float, i_shape, i_tree, i_key_sort (iShape-Rust): clean outlines and their triangles, linked by `crates/kiln-curves` |
| [BSD-3-Clause](BSD-3-Clause-Cycles.txt) | panoramic cameras after Cycles' `kernel/camera/projection.h`: `crates/kiln-ir/src/camera.rs` and `shaders.metal` (k93); the noise of uneven fog in `shaders.metal` (k86), after Cycles' `util/hash.h` and `kernel/svm/noise.h`, from Open Shading Language; its Perlin noise, by way of Cycles, in `kiln_mat.metal` (m01) and `crates/kiln-mat/src/cpu.rs` |
| [BSD-3-Clause](BSD-3-Clause-exrs.txt) | the crate `exr` (exrs contributors): picture layers as OpenEXR, linked by `crates/kiln-files` (and `crates/kiln-cycles`) |
| [MIT](MIT-ColorVideoVDP.txt) | how much worse people find a picture: `crates/kiln-tune/src/people.rs`, a port of the still part of ColorVideoVDP 0.5.8 (2024 Graphics and Displays group, University of Cambridge) |
| [BSD-2-Clause](BSD-2-Clause-pbrt-v3.txt) | pbrt-v3 (1998-2015 Matt Pharr, Greg Humphreys and Wenzel Jakob), on which Cycles' hair (k87) is based |
| [MIT](MIT-three.js.txt) | the Hilbert table in `examples/three/lines_colors.kiln` (2010-2026 three.js authors) |
| [MIT](MIT-sky.txt) | the clear air of `world sky=true` in `crates/kiln-io/src/air.rs` (2022 Fernando García Liñán, 2011-2025 Blender Authors): a port of Blender's `intern/sky/source/sky_multiple_scattering.cpp` |
| [MIT](MIT-nobody.txt) | the colour of skin, the regions of a face and its lines in `crates/kiln-people/src/{tone,zones,creases}.rs` (2026 Ediz Ege Mercan) |
| [MIT](MIT-OpenRigLogic.txt) | the layout and sums of MetaHuman files in `crates/kiln-files/src/dna.rs`, and its two test files (2026 Epic Games, Inc.) |

The BSD-3-Clause text of the OpenEXR ports (`vendor/jolteon/crates/jolteon-cpu/src/exr_dwa.rs`, `exr_piz.rs`) stands in
those files. Ports of Blender itself are GPL-2.0-or-later, named in each file.
The card in front of a lamp (`crates/kiln-parts/src/gobo.rs`, `crates/kiln-mcp/src/pattern.rs`) follows Angelo's `light_shape.py`
(2026 Hyperbond Studio Pte. Ltd., GPL-2.0-or-later); the changes stand in the files.
The sides, heights and stops of lamps by role (`crates/kiln-mcp/src/roles.rs`) come from Angelo's `light_spec.py` (the same owner
and licence).
`vendor/jolteon` keeps its MIT [LICENSE](../vendor/jolteon/LICENSE), `vendor/sculta` its MIT
[LICENSE](../vendor/sculta/LICENSE).
