# Licence texts of ported code

Kiln is GPL-3.0-or-later ([LICENSE](../LICENSE)). These parts are ports of code under other licences; each place names
its source. The texts:

| Text | Used by |
|---|---|
| [Apache-2.0](Apache-2.0.txt) | ports of Blender Cycles (2011-2022 Blender Foundation) in `vendor/jolteon/crates/jolteon-gpu/src/shaders.metal`: the Bevel node (k75), the subsurface random walk (k83), the corrected normal of reflections (k58), and the Vulkan kernels made from that file; the rig layouts in `crates/kiln-parts/src/rigs.rs` (BoneDry, 2026 wrong-nebula, MIT or Apache-2.0) |
| [BSD-3-Clause](BSD-3-Clause-Cycles.txt) | panoramic cameras after Cycles' `kernel/camera/projection.h`: `crates/kiln-ir/src/camera.rs` and `shaders.metal` (k93) |
| [MIT](MIT-three.js.txt) | the Hilbert table in `examples/three/lines_colors.kiln` (2010-2026 three.js authors) |

The BSD-3-Clause text of the OpenEXR ports (`vendor/jolteon/crates/jolteon-cpu/src/exr_dwa.rs`, `exr_piz.rs`) stands in
those files. Ports of Blender itself are GPL-2.0-or-later, named in each file.
`vendor/jolteon` keeps its MIT [LICENSE](../vendor/jolteon/LICENSE), `vendor/sculta` its GPL-3.0
[LICENSE](../vendor/sculta/LICENSE).
