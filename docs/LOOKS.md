# Looks: say where

A graphics term only helps when it comes with a job and a place. "Add ambient occlusion" does
little; "contact AO under the cup, where it meets the table" gives the renderer something to do.
This page lists the terms 3D artists use for realistic and toon images, what each one is for,
where it goes in a Kiln scene, the `.kiln` line that does it, and how far Kiln supports it today.

Status: **both** = the native renderer (fast and pt) and Blender mode; **fast** / **pt** = one
native mode; **Blender** = `render mode=blender` only; **partial** = a simpler version;
**none** = not yet.

## Look presets

Over MCP, every scene has a look preset. New materials, lights, cameras and objects get the
preset's values for any key the agent does not set itself; `scene open` says which preset is on
in one `look:` line.

```text
render look=realistic     # the default (toon for scenes with toon materials or outlines)
render look=cinematic     # realistic, plus a graded picture through a lens
render look=toon
render look=none          # presets off; nothing already in the scene changes
```

Setting `look=` also applies the preset to what the scene already has, but only to values still
at their defaults, so earlier choices stay. The choice is saved in the scene as `extra look "<name>"`.

| Preset | New things get | `render look=` also sets |
|---|---|---|
| realistic | suns `temp=5000 angle=2` (warm, soft edge); mats roughness from noise (native only); mats named water/sea/lake/pool/river/pond `ior=1.333 transmission=0.985 rough=0.05`; mats named leaf/fern/grass/foliage/plant/bush/ivy with a `base_tex` `alpha=mask`; cams with `focus=` `fstop=5.6` | `view=AgX` (was Standard); grey world colour tinted to 8000 K at the same brightness; `fstop=5.6` focused on the middle of the meshes for cameras with no depth of field |
| cinematic | the same as realistic | the same as realistic, and `bloom threshold=1 smooth=0.5 strength=0.2 size=0.6`; `comp` lines `cine_grade` (warm lights, cool shadows), `cine_edge` (slight colour fringe), `cine_vignette`, `cine_grain`; `render shutter=0.5` when the scene has a clip. A scene with its own `comp` lines keeps its grade, a `bloom` line its values. DoF is the camera's: `cam Cam focus=<obj>`. Drop one part with `rm comp cine_grain` |
| toon | mats `toon=looktoon` (soft two-tone ramp, lavender shadow); mesh objects `outline=0.002 ink=lookink` (not planes or flat slabs); `rim=0.2` once the native renderer draws rim light | `view=Standard`; `comp looksat hsv sat=0.75` (when there is no other compositor graph) |
| none | nothing | nothing |

Emissive, unlit and glass materials are left alone by the presets.

## Quality: pt or fast

New scenes (`scene open=<new name>`) carry `render mode=pt`: path traced, with bounced light. The reply asks once
whether best or fast is wanted; `edit render mode=fast` is the quick answer (10-40x). Files that exist keep what they say.

- `render look=realistic|cinematic` sets `mode=pt` in a scene that has not chosen a mode or engine.
- Toon ramps, ink lines and scenes of only unlit or glowing materials render fast by themselves, also with `mode=pt`
  in the scene, unless the scene says `look=realistic|cinematic`.
- `edit check=`, `inspect image=` and stills at half the scene's size or less stay fast. `mode=` on a render call wins.
- A pt film of 12 frames or more answers with its time, measured on its first frames, and with what fast would take.
  The same frames with `mode=fast` stop it.
- Video edits (`strip` lines) draw their scene shots with fast.

## Realistic

| Term | Job | Where in a Kiln scene | Kiln line / setting | Status |
|---|---|---|---|---|
| Colour management (AgX / Filmic) | Keeps highlights from clipping, smooth falloff, lets you use real light values | Scene-wide | `render view=AgX` (default); `look=punchy` / `look=contrast` | both |
| Real-world scale | Light falloff, bevel size, depth of field and texture scale only look right at true size | Every object; one scale reference (a door, a person) next to the hero | 1 unit = 1 m; `inspect what=bbox` | both |
| Sun + sky, Kelvin colour | Direction, colour and intensity in one step; warm key, cool fill | `light <name> sun` from above; `world` | `light Sun sun strength=3 temp=5000 rot=...`; `world color=` (cool) or `hdri=` | both |
| Warm / cool split | Depth: warm direct light, cool shadow and distance | Key light vs world / fill light | `temp=` on each light (3000-5500 warm, 7000+ cool) | both |
| Soft shadows | Penumbra grows with distance; pin-sharp shadows read as CG | Sun and key lights | sun `angle=2` (degrees); point/spot/area `radius=` | both (native point/spot radius is fixed at 0.05 m) |
| Roughness variation | Real surfaces have uneven gloss | Stone, wood, floors, leaves, water | realistic preset, or `mat X x={"jolteon_shader":"rough=..."}` | partial: native only, Blender ignores it |
| Noise bump ("warbles") | Breaks perfectly flat planes | Walls, paper, windows, floors | `normal_tex=` with a noise image | partial (no procedural bump yet) |
| fBm / turbulence | Varied masks for colour, roughness and wear | Drives the masks above | Surface program `noise()` (one octave) | partial |
| Breaking tiling | The eye spots repeated tiles | Large floors, walls, rock faces | Overlay colour / roughness noise on the tiled `base_tex` | partial |
| Texture splatting | Moss, dirt or sand layered where physics puts it | Moss on the shadow side, dirt in cavities | Colour mix in a surface program | partial (colour only, no height blend) |
| Displacement | Real silhouette and shadow, not only shading | Cliffs, bricks, roofs | `geo` lines (set position) | partial |
| Ambient occlusion (contact AO) | Objects sit on surfaces; cavities darken | Contact lines, under objects, about 0.3 m | `ao_tex=` (baked) | partial (no live AO in fast) |
| Global illumination | Colour bleeding; shadows never pure black | Interiors, caves, under trees | `render mode=pt`; fast: world light only | pt; fast partial |
| Volumetric fog / god rays | Atmosphere, depth, light shafts | A box of fog around the scene, density 0.1 or lower; the sun reaches it from outside | `world fog=0.07 fog_aniso=0.4 fog_min=-9,-6,0 fog_max=9,14,7` | both |
| Translucency (thin things) | Light glows through leaves, paper, cloth; a backlit leaf is brighter than a front-lit one | Leaves, petals, curtains, lamp shades, lights behind them | `mat Leaf base_tex="leaf.png" alpha=mask translucency=0.5` (0.3-0.6; the light that comes through takes the base colour, or `translucency_color=`). It is Blender's Mix Shader of the material and a Translucent BSDF, so gloss drops as the factor rises; still casts a shadow | both |
| Subsurface scattering (thick things) | Soft shadow edges on skin, red ears and fingers against the light, waxy depth | Faces, hands, ears, candles, milk, marble | `mat Skin base=0.8,0.5,0.38 rough=0.45 subsurface=1` (skin radius built in); wax: `subsurface_radius=0.012,0.008,0.004` (metres per colour). Needs closed meshes at real size; an oil film is `clearcoat=0.2 clearcoat_rough=0.35` | both: `pt` walks through the shape as Cycles does; `fast` lights one point of the profile per sample and shines through by thickness |
| Alpha mask (cut-outs) | Cheap leaf, fern and fence silhouettes | Foliage cards, fences, grass | `mat Leaf base_tex="leaf.png" alpha=mask cutoff=0.5` | both |
| Scatter variation | No stamped copies | Ferns, rocks, grass | `geo` scatter with random scale / rotation | partial (no minimum distance) |
| Poisson-disk scatter | Even spacing with no clumps | Plant scatter | `geo` scatter | partial (random only) |
| Water | Glossy, refractive water with depth | Pools, rivers, lakes | `mat Water ior=1.333 transmission=0.985 rough=0.05` | both (no volume absorption yet) |
| Reflections | Objects need something to reflect | Water, metal, glass, floors | `world reflect=`, mirror materials | both |
| Depth of field | One plane sharp; everything sharp reads as CG | Hero shots, close-ups | `cam Cam focus=<obj> fstop=5.6` (3-5.6 portrait, 11 city, 24 landscape) | both |
| Motion blur | Fast things streak; sharp fast motion strobes | Moving cameras, cars, wings, falling cloth | `render shutter=0.5` (frames the shutter is open, as Blender: 0.5 = 180 degrees, 0 = off) | both: `pt`, and `fast` from 2 samples (one pose per sample) |
| Bloom / glare | Glow around bright lights and emission | Post | `bloom threshold=0.8 strength=0.5 size=0.5` | both |
| Bevel | Edges catch highlights | Every hard edge | `mat Metal bevel=0.01` (metres; rounds the shading, not the shape) | pt and Blender Cycles |
| Edge wear | Paint chips at edges and sun-facing sides | Planks, painted metal | none | none |
| Fractal tree | Branching trees | Forests | none | none |
| Flow-map water | Water that moves along banks | Rivers, falls | none | none |
| Particles | Spray, dust, fireflies | Waterfalls, forest floor | `particles` lines ([PARTICLES.md](PARTICLES.md)) | both |

A low sun leaves a bright gloss on a rough floor (grazing gloss). Kiln `fast` and `pt` follow Cycles there, not EEVEE,
which leaves it out: measured with the sun at 12 degrees on `rough=0.7`, red 202 (fast), 198 (pt), 205 (Cycles), 138 (EEVEE).

## Toon

| Term | Job | Where in a Kiln scene | Kiln line / setting | Status |
|---|---|---|---|---|
| Toon ramp (Shader to RGB) | Cuts diffuse light into hard bands | Every character and background material | `mat X toon=3` (bands fitted to the lights) or `toon=<ramp>`; `ramp R constant 0:... 0.5:1,1,1` | fast, pt and Blender EEVEE |
| Soft cel edge | A painted edge, not a razor | The shadow border | `ramp R linear` with stops 0.45 / 0.55 of the lit range (toon preset) | fast and Blender EEVEE |
| Coloured shadow | Tinted shadows, never black or grey | Skin, clothes, ground | Ramp shadow stop in lavender (#E7DDF3 family), as the toon preset | fast and Blender EEVEE |
| Standard view transform | AgX / Filmic mute flat colour | Scene-wide | `render view=Standard` | both |
| Lower saturation | Standard view makes colour stronger | Scene-wide (textures) | `comp looksat hsv sat=0.75` | both |
| Inverted-hull outline | A readable silhouette | Characters and props, not floors | `obj X outline=0.002 ink=<mat>` (2 mm on a 1 m subject); ink warm brown #90766F, not black | fast and Blender; native ink draws black for now |
| Line Art | Inner lines and creases | Characters | `lineart` lines | fast and Blender |
| Rim light | Separates the subject from the background | Hair, shoulders, edges | `mat X rim=0.2` | Blender Cycles; native soon (the toon preset turns it on when it lands) |
| Same shader on the background | Background and character read as one image | Ground, set | Background materials use the same `toon=` ramp | fast and Blender EEVEE |
| One effect only | Halftone, posterize, lens blur: pick one | Post | `comp` lines | partial |
