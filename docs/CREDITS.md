# Credits

**Code**
- [Jolteon](https://github.com/wrong-nebula/jolteon) (renderer, MIT) and [Sculta](https://github.com/wrong-nebula/sculta)
  (modelling, MIT since 0.6.0) are in `vendor/` with our changes listed in `KILN_PATCHES.md`.
- Parts of the renderer are ports from Blender (GPL-2.0-or-later), [Cycles](https://www.cycles-renderer.org) (Apache-2.0,
  BSD-3-Clause: the nodes of material graphs, the bevel node, the subsurface walk, hair, sheen, thin film and rough matt surfaces),
  [Open Shading Language](https://github.com/AcademySoftwareFoundation/OpenShadingLanguage) (Sony Pictures Imageworks Inc.,
  et al., BSD-3-Clause: Perlin noise and panorama projections, by way of Cycles) and OpenEXR (BSD-3-Clause). Texts and places: [LICENSES](../LICENSES/README.md). Blender is also what we measure against.
- [Rapier](https://github.com/dimforge/rapier) (Apache-2.0) moves the solid bodies.
- [Open Image Denoise](https://github.com/RenderKit/oidn) (Intel, Apache-2.0) is loaded when you install it; it is not
  included.
- [`kiln ref`](REF.md#the-networks) fetches three things on its first use; they are not included either:
  [Depth Anything 3](https://github.com/ByteDance-Seed/Depth-Anything-3), its base model (ByteDance Seed, Apache-2.0, as
  [ONNX file](https://huggingface.co/onnx-community/depth-anything-v3-base) by onnx-community),
  [GeoCalib](https://github.com/cvg/GeoCalib) (Alexander Veicht, Paul-Edouard Sarlin, Philipp Lindenberger and Marc Pollefeys, ETH Zurich,
  [*GeoCalib: Learning Single-image Calibration with Geometric Optimization*](https://arxiv.org/abs/2409.06704), ECCV 2024; weights
  [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), as [ONNX file](https://huggingface.co/ivamic/geocalib-pinhole-onnx) by ivamic) and
  [ONNX Runtime](https://github.com/microsoft/onnxruntime) (Microsoft, MIT). The weights are used as they are; the search that turns GeoCalib's
  fields into lens and tilt is written again in Rust.
- [`add part=person`](PEOPLE.md) fetches [GNM v4](https://huggingface.co/google/gnm-v4) on its first use: Google's statistical model of the human
  head and body (Apache-2.0). It is not included. The colour of skin from pigment and blood, the regions of a face and the way its lines run are
  ported from [nobody](https://github.com/EddizEge/nobody) (Ediz Ege Mercan, MIT); absorption of blood: Scott Prahl, of melanin: Steven Jacques
  ([omlc.org](https://omlc.org)).
- [MetaHuman files](CLI.md#files-from-other-programs): the layout of a `.dna` file, and how a face is worked out from it, follow Epic's
  [OpenRigLogic](https://github.com/EpicGames/OpenRigLogic) (MIT), written anew in Rust; its two open test files are in our tests.

**Films.** The mole film is our remake of [a short film by Kaveh R (@rezaistudio)](https://x.com/rezaistudio/status/2123758967109362147) that was made with
Seedance 2.5: 52 shots, 114 s at 24 frames a second, around 6.5 s a picture and 5 hours of drawing on two machines together, a Mac mini (M6) and
a laptop GPU (RTX 3050 Laptop). Most shots were drawn at 3072x1728 and enlarged to 4K. No picture and no sound of the original is in ours. Every
part, photo and sound in it, with its maker and licence: [credits of the mole film](CREDITS_MOLE.md).

**The Tokyo pictures** follow shots of [*Tokyo, Japan*](https://www.youtube.com/watch?v=AcTym3OESBI) by
[Around The World 4K](https://www.youtube.com/@aroundtheworld4k), a film by Daniel Turda. The left half of the comparison is that film, short and
small, only to compare; all rights in it stay with its makers. We measured the video, no picture and no sound of it is in our scenes. Models,
surfaces, people and cars are made by our own scripts, the names on our signs and lanterns are other ones. The sky behind the Skytree is in the table
below; the Japanese writing uses free fonts (SIL Open Font License).

**The mole picture** is one frame from the work on the mole film.

**Pictures.** Outside the mole film all third-party assets are CC0, from [Poly Haven](https://polyhaven.com/license) if no other place is named.
None of them are in this repository, except one small photo for a test ([pine bark](https://wordpress.org/photos/photo/75768cf79b), Bigul
Malayi, WordPress Photo Directory, CC0):

| Asset | By | Seen in |
|---|---|---|
| [Vintage Microscope](https://polyhaven.com/a/vintage_microscope) | Luis José Fernández Rodríguez | microscope |
| [Studio Small 03 (sky)](https://polyhaven.com/a/studio_small_03) | Greg Zaal | microscope |
| [Sofa 02](https://polyhaven.com/a/sofa_02) | Kirill Sannikov | room, physics, particles |
| [Modern Arm Chair 01](https://polyhaven.com/a/modern_arm_chair_01) | Vibrant Nordic | room |
| [Modern Coffee Table 01](https://polyhaven.com/a/modern_coffee_table_01) | Amin | room, physics |
| [Potted Plant 01](https://polyhaven.com/a/potted_plant_01), [02](https://polyhaven.com/a/potted_plant_02) | Rico Cilliers | room |
| [Potted Plant 04](https://polyhaven.com/a/potted_plant_04) | James Ray Cock | room |
| [Throw Pillows 01](https://polyhaven.com/a/throw_pillows_01) | Serhii Khromov | room |
| [Ceramic Vase 01](https://polyhaven.com/a/ceramic_vase_01) | James Ray Cock | room |
| [Wooden Bowl 01](https://polyhaven.com/a/wooden_bowl_01) | Oliver Harries | room |
| [Wall Clock](https://polyhaven.com/a/wall_clock) | PierreB3D | room |
| [Book Encyclopedia Set 01](https://polyhaven.com/a/book_encyclopedia_set_01) | John Malcolm | room |
| [Residential Garden (sky)](https://polyhaven.com/a/residential_garden) | Greg Zaal, Rico Cilliers | room, physics |
| [Wood Floor](https://polyhaven.com/a/wood_floor) | Dimitrios Savva | room, physics, particles |
| [Painted Plaster Wall](https://polyhaven.com/a/painted_plaster_wall) | Amal Kumar | room, physics, particles |
| [Clay Plaster](https://polyhaven.com/a/clay_plaster) | Amal Kumar | room |
| [Oak Veneer 01](https://polyhaven.com/a/oak_veneer_01), [Black Walnut Veneer 01](https://polyhaven.com/a/black_walnut_veneer_01) | Jenelle van Heerden | room |
| [Brown Leather](https://polyhaven.com/a/brown_leather) | Rob Tuytel | room |
| [Ground Grey](https://polyhaven.com/a/ground_grey) | Rob Tuytel | agent test |
| [Poly Wool Herringbone](https://polyhaven.com/a/poly_wool_herringbone), [Rough Linen](https://polyhaven.com/a/rough_linen), [Knitted Fleece](https://polyhaven.com/a/knitted_fleece), [Wool Boucle](https://polyhaven.com/a/wool_boucle) | colormass, Rico Cilliers | room, physics |
| [Tree Bark 03](https://polyhaven.com/a/tree_bark_03), [Bark Brown 01](https://polyhaven.com/a/bark_brown_01) | Rob Tuytel | squirrel |
| [Bark Willow 02](https://polyhaven.com/a/bark_willow_02), [Japanese Sycamore](https://polyhaven.com/a/japanese_sycamore) | Charlotte Baglioni | squirrel |
| [Leaves Forest Ground](https://polyhaven.com/a/leaves_forest_ground), [Roots](https://polyhaven.com/a/roots) | Dimitrios Savva, Dario Barresi | squirrel |
| [Cracked Red Ground](https://polyhaven.com/a/cracked_red_ground), [Excavated Soil Wall](https://polyhaven.com/a/excavated_soil_wall) | Amal Kumar | squirrel |
| [Shrub Sorrel 01](https://polyhaven.com/a/shrub_sorrel_01) | Rico Cilliers | squirrel |
| [Leaf Set 030](https://ambientcg.com/a/LeafSet030), [Leaf Set 012](https://ambientcg.com/a/LeafSet012), from [ambientCG](https://docs.ambientcg.com/license/) | ambientCG | squirrel |
| [Limpopo Golf Course (sky)](https://polyhaven.com/a/limpopo_golf_course) | Dimitrios Savva, Jarod Guest | Tokyo |
| [Rural Asphalt Road (360 picture)](https://polyhaven.com/a/rural_asphalt_road) | Alexander Scholten | 360 places: table on a road |
| [Little Common Recreation Ground, Bexhill (360 picture)](https://commons.wikimedia.org/wiki/File:Little_Common_Recreation_Ground,_Bexhill_(360_panorama).jpg), Wikimedia Commons | Alexis Markwick | 360 places: table on a sports field |

Everything else in the pictures is ours. Label font: DejaVu Sans.
