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
| realistic | suns `temp=5000 angle=2` (warm, soft edge; not the sun of a real sky, `sky=true`); mats roughness from noise (native only); mats named water/sea/lake/pool/river/pond `ior=1.333 transmission=0.985 rough=0.05`; mats named leaf/fern/grass/foliage/plant/bush/ivy with a `base_tex` `alpha=mask`; cams with `focus=` `fstop=5.6` | `view=AgX` (was Standard); grey world colour tinted to 8000 K at the same brightness; `fstop=5.6 sharp=<what it shows>` for cameras with no depth of field: the focus lies on the subject (its eye or face, else its front) and follows it |
| cinematic | the same as realistic | the same as realistic, and `bloom threshold=1 smooth=0.5 strength=0.2 size=0.6`; `comp` lines `cine_grade` (warm lights, cool shadows), `cine_edge` (slight colour fringe), `cine_vignette`, `cine_grain`; `render shutter=0.5` when the scene has a clip. A scene with its own `comp` lines keeps its grade, a `bloom` line its values. DoF is the camera's: `cam Cam focus=<obj>`. Drop one part with `rm comp cine_grain` |
| toon | mats `toon=looktoon` (soft two-tone ramp, lavender shadow); mesh objects `outline=0.002 ink=lookink` (not planes or flat slabs); `rim=0.2` once the native renderer draws rim light | `view=Standard`; `comp looksat hsv sat=0.75` (when there is no other compositor graph) |
| none | nothing | nothing |

Emissive, unlit and glass materials are left alone by the presets.

## Quality: pt or fast

New scenes (`scene open=<new name>`) carry `render mode=fast`, and nobody is asked. Best quality is `edit render mode=pt`:
path traced, with bounced light, and slower. The first finished picture of a new scene says so once, with the seconds a
picture takes on this machine (measured on earlier pt pictures, else a guess from the fast ones). Files that exist keep
what they say.

- `render look=realistic|cinematic` sets `mode=pt` in a scene that has not chosen a mode or engine.
- Toon ramps, ink lines and scenes of only unlit or glowing materials render fast by themselves, also with `mode=pt`
  in the scene, unless the scene says `look=realistic|cinematic`.
- `edit check=`, `inspect image=` and stills at half the scene's size or less stay fast. `mode=` on a render call wins.
- A pt film of 12 frames or more answers with its time, measured on its first frames; a video edit also with what fast would take.
  The same frames with `mode=fast` stop it.
- Such a film is drawn with as few samples as people hardly tell from 64, unless the call or the scene names `spp=`. Kiln tests
  that before the first frame and keeps what it found in `<scene>.tune`; the time of the film comes after the tests, from `wait`.
  `inspect what=tune` shows the result, `inspect what=help sel=tune` tells the rest, `render tune=off` switches it off.
- Video edits (`strip` lines) draw every shot in its scene's own mode; `mode=` on the render call wins. Contact sheets are fast.

A new scene also has one lamp, `Key`, up to the left of the camera and turned to the place of the first thing. When an edit brings
a sun, a sky picture (`hdri=`) or the first other lamp and nobody has set `Key`, it is taken out and the reply says so with the
line that brings it back.

A new lamp (`light Soft area pos=2,-3,2`) needs no more than its place: it points at what the camera shows, and an area lamp is
0.4 of its distance wide. `edit light Soft power=auto` gives the power that makes white look white there. What the line says stays.

## Views and LUT files

`render view=` turns light into picture colours. A name outside this list is an error that lists them.

| view | what it does | drawn by |
|---|---|---|
| `AgX` (default) | soft highlights that go to white, muted colour; takes `look=` | all |
| `Filmic` | Blender's older film curve | all |
| `Standard` | no curve: flat colour, toon, logos | all |
| `aces` (`"ACES 1.3"`) | more contrast, strong colour; the short formula of the ACES 1 curve, close to the full transform, not equal | all; `mode=blender` uses Blender's own ACES 1.3 |
| `khronos` (`"Khronos PBR Neutral"`) | product pictures: base colours stay as they are, only highlights bend | all |
| `"ACES 2.0"`, `"Filmic Log"`, `"False Color"`, `Raw` | Blender's | `mode=blender` only |

`render lut="film.cube"` puts a colour table on the finished picture, after the view, look, exposure and gamma. It reads the
`.cube` files that DaVinci Resolve, Photoshop and most grading programs write: 1D, 3D, or both in one file. The path is
relative to the `.kiln` file. `lut_mix=` from 0 to 1 is how much of it. The table must be made for a normal (sRGB / Rec.709)
picture; one made for a camera's log footage gives wrong colours, as nothing in the file says which it is.

```
render view=aces exposure=0.3 lut="film.cube" lut_mix=0.6
```

## Realistic

| Term | Job | Where in a Kiln scene | Kiln line / setting | Status |
|---|---|---|---|---|
| Colour management (AgX / Filmic) | Keeps highlights from clipping, smooth falloff, lets you use real light values | Scene-wide | `render view=AgX` (default); `look=punchy` / `look=contrast` | both |
| Tones of a real picture (colour match) | Dark, middle and light parts get the brightness and the tint they have in a photo or film frame | Matching a reference, cutting renders into real footage | `kiln edit shot.kiln 'comp Match grade like=real.jpg'`, a film with `at=<second>`; `kiln look real.jpg vs=mine.png` says what the light has to do first ([CLI.md](CLI.md#match-a-real-picture)) | both, and Blender |
| Film look from a file (LUT) | The colours of a film stock or a grade made in another program | Scene-wide, last step | `render lut="film.cube" lut_mix=0.6` ([Views and LUT files](#views-and-lut-files)) | native |
| Rounded edges | A thin line of light on every edge; edges as sharp as the mesh look computer made | Everything made by hand or machine | `render round=auto`: 0.8 % of each object, on large things 5 mm + 0.2 %; `round=0.004` = 4 mm for all. `mat X bevel=0.003` sets it for a material, a tiny one (`bevel=0.0001`) keeps its edges sharp. Costs almost nothing from afar; close by 5 to 12 % more time in fast, 11 to 14 % in pt. Only the light bends, not the outline; inner corners, glass, moving skins and meshes over 100,000 triangles are left out | both, the same; not in Blender (there: `mat bevel=`, Cycles only) |
| Real-world scale | Light falloff, bevel size, depth of field and texture scale only look right at true size | Every object; one scale reference (a door, a person) next to the hero | 1 unit = 1 m; `inspect what=bbox` | both |
| Sun + sky, Kelvin colour | Direction, colour and intensity in one step; warm key, cool fill | `light <name> sun` from above; `world` | `light Sun sun strength=3 temp=5000 rot=...`; `world color=` (cool) or `hdri=` | both |
| Warm / cool split | Depth: warm direct light, cool shadow and distance | Key light vs world / fill light | `temp=` on each light (3000-5500 warm, 7000+ cool) | both |
| Soft shadows | Penumbra grows with distance; pin-sharp shadows read as CG | Sun and key lights | sun `angle=2` (degrees); point/spot/area `radius=` | both |
| Soft box, window | The highlight of an evenly bright rectangle reads as CG | Product, portrait, interior | area light `soft=0.6` (brightness fades towards the edge, 0 to 1, same power), `spread=60` (a grid: the light stays in that angle) | both, neither in EEVEE |
| Main, soft and edge lamp | One lamp from the camera gives a flat thing with a hard shadow. A main lamp from the side gives form, a soft one opens the shadows, an edge lamp from behind parts a dark thing from a dark wall | Products, characters, props | `edit add lights=main,soft,edge of=Bottle` places and measures ordinary lamps Key, Fill and Rim round the thing as the camera sees it: 3 W/m2, 1/8 of it, +0.5 stops; Rim lights the thing alone (`only=`), so the floor stays calm. One of them also with `side= up= stops= size= name=`. It is a calm light; for drama keep one hard lamp and add only `add lights=soft of=X stops=-5`. `inspect what=light` says what each lamp gives the thing | both |
| Light through a window (gobo) | An even lamp says studio; panes, slats or leaves on the wall say a place and an hour | Product, still life, interior | `edit light Key pattern=window aim=Bottle` (also `blinds`, `leaves`; `none` takes it off). It writes a small lamp and a black card `Key_pattern` in front of it: `size=` softens, `obj Key_pattern scale= pos=` changes the pattern | both |
| Roughness variation | Real surfaces have uneven gloss, and no two copies are quite equal | Stone, wood, floors, metal, crockery | realistic preset, or `mat X vary=1` (0..1): the pattern sticks to the object and fits its size; three or more copies of a mesh, in any size, also differ a little in brightness and gloss, and so do all trees or bushes of a kind (seed, size and `detail` have no say). Their number comes from the place: it changes slowly, groves of about 40 m in a wood, plus a little per copy. A graph or a gloss picture keeps its own gloss. `vary=0` turns it off. Not on deforming bodies and particle copies | fast, pt; Blender leaves it out |
| Metals by name | The measured colour of the metal | Rings, taps, instruments | `mat Ring base=gold` (also `brass copper chrome`): sets `metal=1` and a polished `rough`, which your own keys override | both |
| Noise bump ("warbles") | Breaks perfectly flat planes | Walls, paper, windows, floors | `normal_tex=` with a noise image | partial (no procedural bump yet) |
| fBm / turbulence | Varied masks for colour, roughness and wear | Drives the masks above | Surface program `noise()` (one octave) | partial |
| Breaking tiling | The eye spots repeated tiles | Large floors, walls, rock faces | Overlay colour / roughness noise on the tiled `base_tex` | partial |
| Texture splatting | Moss, dirt or sand layered where physics puts it | Moss on the shadow side, dirt in cavities | Colour mix in a surface program | partial (colour only, no height blend) |
| Displacement | Real silhouette and shadow, not only shading | Cliffs, bricks, roofs | `geo` lines (set position) | partial |
| Ambient occlusion (contact AO) | Objects sit on surfaces; cavities darken | Contact lines, under objects, about 0.3 m | `ao_tex=` (baked) | partial (no live AO in fast) |
| Global illumination | Colour bleeding; shadows never pure black | Interiors, caves, under trees | `render mode=pt`; fast: world light only | pt; fast partial |
| Fill light without shadow | Lifts dark sides, adds no second shadow | Portraits, products, night scenes | `light Fill area power=40 shadow=off` (its light passes through everything, as with Blender's Shadow switch off) | both, also in fog |
| Light for one subject | A rim, eye or key light that does not spill onto the set | Portraits, products, cars | `light Rim area power=60 only=Body,X` (each object with everything below it; also a thing that a `code` block makes, or the block; other things still shadow it, fog does not show it; `only=none` takes it off), as Blender's light linking | both, and Blender |
| Unlit surface | Shows its own colour, takes no light and throws no shadow | Painted skies, screens, cards, flat signs | `mat Sky base=0.5,0.7,1 unlit=true`; as in Blender's importer only the camera sees it: it lights nothing and does not show in mirrors or through glass in `pt` | both |
| Objects in a photo or film | The object stands in the footage: its shadow falls on the real ground, a real thing hides it | Cars on roads, products on tables, creatures in rooms | `render transparent=true` writes PNGs without the world (its light stays); `obj Ground ... shadow_catcher=true` shows only the shadows on it; `obj Pillar ... holdout=true` cuts out what stands in front in the footage. Colour that objects throw on a catcher is left out, and `camera=false` objects cast no shadow there | both; in Blender the catcher needs Cycles |
| Volumetric fog / god rays | Atmosphere, depth, light shafts | Woods, halls, stages; trunks, leaves and windows cut the beams | `world color=... fog=0.07 fog_aniso=0.4 fog_min=-9,-6,0 fog_max=9,14,7` (density per metre; the box lets the sun in, fog without a box swallows it as in Blender). Glowing meshes light the fog around them (`pt`). Uneven, drifting: `fog_noise=0.6 fog_noise_size=2 fog_wind=0.4,0,0` | both; `fog_bounces=4` for thick bright fog (`pt` exact, `fast` close) |
| Ground mist | Lifts the subject off the ground, hides the horizon | Fields, lakes, graveyards at dawn | `world fog=0.35 fog_height=0.5 fog_base=0.2` (full density up to `fog_base`, then 1/e per `fog_height` metres; lets the sun in without a box) | both |
| Real sky | A sky and a sunlight that fit each other at every hour: blue at noon, gold and red when the sun is low, dusk below the horizon | Everything outdoors without an HDRI | `world sky=true` + `light Sun sun rot=70,0,30 sky=true` (`rot` x = 90 minus the sun's height; the lamp's `strength` is then a factor; `world strength` scales the sky alone; hazy: `sky_dust=4`; sky and sun are scaled together so that a picture stays readable from noon to blue hour, the sun up to 12 degrees below the horizon: `rot=102,0,30`) | both, and Blender |
| A place from one 360 picture | A real place around the scene with its light, sun and ground, for the cost of a picture | Streets, fields, woods, mountains behind and around the subject, when the camera stays near one spot | `world pano=polyhaven:rural_asphalt_road ground=1.6` or `pano=place.jpg` (`.exr`, `.hdr`, `.jpg`, `.png`; twice as wide as high). `ground=` is how high the camera stood that took it: the lower part is then flat ground at z = 0 that takes real shadows. Without it all of the picture is far away. `dome=40` metres to where trees and walls rise (the reply measures it where the ground has a clear edge), `pano_at=x,y` the spot (else below the first camera), `rot=0,0,90` turns it. A photo with 8 bits has lost its sun: it is found where the picture burnt out, and its strength is an estimate. A sun lamp of your own replaces it. The reply says what was measured and how fast the camera may travel. A place built in Kiln works too: a camera with `pano=equirect` makes its picture | both, and Blender |
| A place from one ordinary photo | The scene stands in a photo as a phone takes it: background, ground with shadows, light and the camera that fits | "Put my chair into this room", a car on this street, a thing on this table | `world photo=beach.jpg horizon=0.45` (`horizon=` eye level, 0 upper and 1 lower edge; `lens=`, `ground=` how high it was held; all in [PICTURES.md](PICTURES.md#a-place-from-one-ordinary-photo)). Only the side in the photo is real: turn and zoom, travel under a metre; without `depth=` nothing goes behind what stands in it | fast and pt |
| A place from a 360 film | A real street, sea or drive around the scene that goes on: cars pass, people walk, waves roll, for the cost of a picture a frame | The subject stands or drives in a place that lives, the camera stays near one spot and turns | `world pano=drive.mp4 ground=1.6` (`.mp4`, `.mov`, `.webm`, `.mkv`, or numbered pictures `drive_####.jpg`), all else as for one 360 picture. Frame by frame with the scene, from its first frame; a shorter film stands still at its end. Up to 4096 pixels wide. The light is the mean of eight of its pictures and stays, so nothing flickers; the reply says when it changes by more than one stop, then cut it into scenes. Its cars throw no shadow on your things and pass behind them only. A film made in Kiln works too: `cam C pano=equirect` | fast and pt; Blender shows the first picture |
| Real land far away (photo backdrop) | A real mountain, coast or city behind the scene, with all its detail, for the cost of one picture | Everything that is a kilometre away or more, while the camera moves some metres | `add photo=alps.jpg name=Alps far=4000`: one photo (link or file), more in [PICTURES.md](PICTURES.md#far-land-from-one-photo). Haze lies before it as before everything, water and mirrors show it, it throws no shadow. In `fast`, water shows it with `render x={"eevee":{"use_raytracing":true}}` | both |
| Far world as one picture (backdrop, matte painting) | Saves the time of a far world that looks the same in every frame: it is drawn once for the shot, from the middle of the camera's way, and stands behind the near things as a flat picture | Mountains, a town, a wood behind the scene, in a film whose camera moves slowly. One shot, one camera, no big turn | `render far=auto` takes the nearest distance at which nobody sees that it is flat (2 pixels over the shot); `far=300` = metres. The reply says how much it slides and which distance would be right. A `pt` film without it that would clearly gain says so in the last line of its reply (24 frames or more, and at least 40 % of the picture is far away; both numbers are chosen, not measured). Light, shadows and mirrors still meet the real things. What moves is drawn in every frame, but its shadow does not reach the picture; smoke, water and trees in the wind stand still in it. Even haze in front of it is drawn into it and costs nothing any more; beams, smoke, clouds and shadows that move through the air stay alive (Kiln compares the air along the way and says what it took; `far_fog=live` or `still` decides it) | fast and pt |
| Still world (tripod shot) | Traces the parts that stand still once and in every frame only what changes: the movers, their shadows, mirror images and bounced light. A small car in a room took a third of the time | Films in `pt` whose camera stands still and little moves. A camera on a tripod is the cheapest shot there is | `render still=auto`. The reply says how much was traced: `still: 5 % of the picture traced`. Lamps that change, wind in all plants, fire, particles or a moving camera switch it off, and the reply says why. So do layers. For `.mp4` and for a row of pictures (`f_####.png`); a single picture is always traced in full | pt |
| Hour and place | Light, sky and shadows change together with the hour; guessed angles rarely fit a real evening | Outdoors, a window in the wall | `edit world time=golden` (dawn sunrise noon golden sunset blue dusk), `edit world place=38.72,-9.14 date=2027-03-21 time=17:40+0` for a real place and moment, or `edit world sun=3,250` (height, direction: 0 = +Y = north, 90 = +X). It writes `light Sun` and `world sky=true` of the row above; later lines keep the place | both, and Blender |
| Clouds | A sky with something in it: sunlit heads and grey undersides, rims that glow when the sun is behind them, shadows that wander over the land | Landscapes, flights, harbours, anything under a wide sky | `world sky=true clouds=broken` + `light Sun sun rot=60,0,30 sky=true` (`few`, `broken`, `overcast` or a share like `clouds=0.4`; `clouds_height=2000` is their underside in metres, `clouds_wind=8,3` in metres per second, `clouds_seed=2` gives other ones; the camera may fly above or into them) | both; Blender gets a picture of them without movement and shadows |
| Haze in the valleys | Gives a land its size: valleys fill with light air, ridges stand clear, far hills turn pale and blue | Mountains, hills, coasts, flights over a land | `world color=0.35,0.5,0.8 fog=0.0006 fog_color=0.75,0.87,1 fog_height=60 fog_over=Ground` (`fog_base` and `fog_height` count from the surface of `Ground`, one or more objects, not from z = 0; lit where the sun reaches it, blue from the sky in the shade). For pale mountains far away, `fog=0.0002 fog_color=0.75,0.87,1` without `fog_height`: a low layer seen along kilometres lets hardly any light through and goes dark | both |
| Photo scan (Gaussian splats) | A real place or thing with all its small detail, from photos | A room, a garden or a statue around or behind your own objects | `import "room.ply"` or `.spz`, then `obj` keys as for any object; `mat <scan> base=1,0.9,0.8` tints it. Meshes hide splats and splats hide meshes, with clean edges and depth of field. The scan brings its own light: lamps do not change it, it casts no light or shadow, and mirrors, glass and fog do not show it. To let an object stand on it, put a `shadow_catcher=true` plane there. `render view=Standard` keeps the colours of the photos. A camera that sees a scan from where no photo was taken shows holes | fast, pt; not in Blender, not for `pano=` and `ray=` cameras |
| Smoke, dust, steam, clouds | Gives light something to hit | Over a fire, a cup, a dusty room, a machine | `mat Puff volume=3 volume_soft=0.6 volume_noise=0.9 volume_noise_size=0.45 volume_wind=0,0,0.3` on a sphere, cube or cylinder; the object is not drawn, its shape is filled (other meshes count as their box); it moves with the object and shadows the ground. At most 8 per scene | both |
| Translucency (thin things) | Light glows through leaves, paper, cloth; a backlit leaf is brighter than a front-lit one | Leaves, petals, curtains, lamp shades, lights behind them | `mat Leaf base_tex="leaf.png" alpha=mask translucency=0.5` (0.3-0.6; the light that comes through takes the base colour, or `translucency_color=`). It is Blender's Mix Shader of the material and a Translucent BSDF, so gloss drops as the factor rises; still casts a shadow | both |
| Subsurface scattering (thick things) | Soft shadow edges on skin, red ears and fingers against the light, waxy depth | Faces, hands, ears, candles, milk, marble | `mat Skin base=0.8,0.5,0.38 rough=0.45 subsurface=1` (skin radius built in); wax: `subsurface_radius=0.012,0.008,0.004` (metres per colour). Needs closed meshes at real size; an oil film is `clearcoat=0.2 clearcoat_rough=0.35` | both: `pt` walks through the shape as Cycles does; `fast` lights one point of the profile per sample and shines through by thickness |
| Alpha mask (cut-outs) | Cheap leaf, fern and fence silhouettes | Foliage cards, fences, grass | `mat Leaf base_tex="leaf.png" alpha=mask cutoff=0.5` | both |
| Scatter variation | No stamped copies | Ferns, rocks, grass | `geo` scatter with random scale / rotation | partial (no minimum distance) |
| Poisson-disk scatter | Even spacing with no clumps | Plant scatter | `geo` scatter | partial (random only) |
| Water | Glossy, refractive water with depth | Pools, rivers, lakes | `mat Water ior=1.333 transmission=0.985 rough=0.05` | both (no volume absorption yet) |
| Glass | Shows what stands behind it, bent | Bottles, lenses, windows (thin ones: `alpha=blend`) | `mat Glass transmission=1 rough=0.02 ior=1.45`. `fast` and EEVEE trace the refracted ray by themselves; `render x={"eevee":{"use_raytracing":false}}` turns that off; `true` also traces reflections in `fast`, as EEVEE does anyway (see below) | both |
| Coloured glass | Bottles, stained windows, lenses | Bottles, vases, windows, liquids | `mat Bottle base=#4a8a5c rough=0.05 transmission=1`: a solid takes `base` once, a single sheet its square root, as in Blender; `base_tex=` works too. Without `base=` glass is clear (`1,1,1`) | both; its shadow is a full one, `shadow=clear` lets the colour through |
| Window glass | Sun and sky come in through the pane, tinted by it, and no shadow of the pane | Rooms, cars, greenhouses, stained windows, light shafts in fog | `add part=window_frame` has it already; own panes: `mat Pane transmission=1 rough=0 shadow=clear`; `base=` tints the light. Off: `shadow=full`. Without it glass throws a full shadow, as in Blender: light behind a pane then only comes from paths that happen to meet the lamp, which is slow and grainy. The camera and mirrors still see real glass. No `base_tex=` in the shadow: the plain `base=` counts | both; Blender gets the same as nodes |
| Room light | `fast` lights a closed room with the light of the room, not with the sky through the walls: white walls stay white, wood stays brown, polished floors and satin metal mirror the room | Rooms, halls, cars, caves, stage sets | by itself, nothing to write: the path tracer takes one small 360 picture for each second of a cut, between the camera and what it looks at; the reply names the place. Off: `world room_light=false`, on again: `room_light=true`. What is open to the side stays a room (film set, doll house); so does a yard or a small room without its roof or with one of glass; in a wide open place the sky gives the light as before. Lamps and sun are counted once, also through clear glass, and a wall with `camera=false` still keeps the sky out. One place stands for the whole room, so a dark corner gets the same soft light as the wall beside the window, and a strong colour in the room tints walls that do not face it a little. A walk through a door fades to the next room within a second; in the doorway the walls of both rooms have the light of one. Mirrors and glass show the room, also what is not on screen: from the 360 picture, a little soft, and things that stand near the mirror a little out of place, a mirror behind a pane of glass up to a third too bright, a flat mirror on the wall soft. Indoors and out, a mirror shows water and other mirrors with what the camera sees in them, so the lower half of a chrome ball on a lake looks like a dark cone; `mode=pt` shows all of this right | fast; EEVEE has nothing like it |
| Reflections | Objects need something to reflect | Water, metal, glass, floors | `world reflect=`, mirror materials | both |
| Depth of field | One plane sharp; everything sharp reads as CG | Hero shots, close-ups | `cam Cam focus=<obj> fstop=5.6` (3-5.6 portrait, 11 city, 24 landscape) | both |
| Motion blur | Fast things streak; sharp fast motion strobes | Moving cameras, cars, wings, falling cloth | `render shutter=0.5` (frames the shutter is open, as Blender: 0.5 = 180 degrees, 0 = off); an edit that makes the first thing move sets it, unless the scene says `shutter=` or has a drawn look | both: `pt`, and `fast` from 2 samples (one pose per sample) |
| Bloom / glare | Glow around bright lights and emission | Post | `bloom threshold=0.8 strength=0.5 size=0.5` | both |
| Bevel | Edges catch highlights | Every hard edge | `mat Metal bevel=0.01` (metres; rounds the shading, not the shape) | pt and Blender Cycles |
| Fur, hair, grass | Soft outline, colour from root to tip, light that shines through at the rim | Creatures, brushes, meadows, whiskers | `strands Body count=300000 length=0.03 width=0.0002 mat=fur clump=0.6 guard=0.05 root=0.4 tip=1.3 droop=0.4` (width is real: hair 0.00005-0.0001 m, fur up to 0.0005; `near=x,y,z,r` (metres from the object's origin along its axes, its scale counted) or `map=grey.png` for a part of the body; `lean=0,-1,0` combs it; `guides=bob.hair` lays it along curves of your own, a hairstyle, and brings length and direction (the [HAIR file](https://www.cemyuksel.com/research/hairmodels/) of Cem Yuksel, in the object's metres, root first); whiskers: `count=24 near=... segs=8`; grass: `strands Ground count=200000 length=0.25 width=0.006 blade=true up=1 ground=0.7`; thin ears glow from behind with `mat Ear subsurface=1 subsurface_radius=0.012,0.004,0.002`; width is the same on a stretched body; `specular=` on the hair's material scales its white shine and nothing else: 1 as usual, lower = more of its own colour and darker, 0 = no shine) | both; Blender gets the same strands as hair curves with the texture under their roots, bending with the body, but without that number: its hair always has the full shine. `geo ... inst=Tuft` copies them too, `particles inst=` cannot; a scene holds about 2.5 million strands (3 GB) |
| People | Skin that lets light in, pores, eyes with a wet edge, hair of single strands, seams in the clothes | Streets, rooms, portraits, scale in a wide shot | `add part=person name=Mia body=woman age=31 hair=bob,brown top=tee,navy` ([PEOPLE.md](PEOPLE.md)) | both |
| Paint, dirt, splats | Colour that lies where something happened to the thing | Used objects, walls, props, signs | `paint hit splat on=Crate at=0.1,-0.5,0.4 r=0.12 drip=0.2 color=#b01818`, also `stroke` and `dirt` ([PAINT.md](PAINT.md)) | fast, pt, EEVEE; Cycles not checked yet |
| Edge wear | Paint chips at edges and sun-facing sides | Planks, painted metal | none | none |
| Fractal tree | Branching trees | Forests | none | none |
| Flow-map water | Water that moves along banks | Rivers, falls | none | none |
| Particles | Spray, dust, fireflies | Waterfalls, forest floor | `particles` lines ([PARTICLES.md](PARTICLES.md)) | both |

A low sun leaves a bright gloss on a rough floor (grazing gloss). Kiln `fast` and `pt` follow Cycles there, not EEVEE,
which leaves it out: measured with the sun at 12 degrees on `rough=0.7`, red 202 (fast), 198 (pt), 205 (Cycles), 138 (EEVEE).

Glass in `fast` and EEVEE is not the same picture, and that is meant: EEVEE finds only what the picture itself shows and puts plain sky where
the bent ray leaves it, `fast` finds the object, as the path tracer does.

**Older scenes with glass look different in EEVEE.** A scene with a `transmission` material that says nothing about raytracing used to
render without it, and the glass showed the sky only. Now both modes trace the bent rays. In `fast` nothing else changes. EEVEE has one
switch for the whole scene, so its opaque surfaces trace reflections and nearby light too: a glass ball, a box and a wall on a `rough=0.3` table
(640x360, 64 samples) change by 4.2 of 255 levels on average, half of the pixels by more than 2, and the table now reflects the box.
`render x={"eevee":{"use_raytracing":false}}` brings the old picture back, in both modes. It stays through export and import, and a live Blender
session follows when glass comes or goes.

## Toon

| Term | Job | Where in a Kiln scene | Kiln line / setting | Status |
|---|---|---|---|---|
| Toon ramp (Shader to RGB) | Cuts diffuse light into hard bands | Every character and background material | `mat X toon=3` (bands fitted to the lights) or `toon=<ramp>`, off again with `mat X toon=none`; `ramp R constant 0:... 0.5:1,1,1` | fast, pt and Blender EEVEE |
| Soft cel edge | A painted edge, not a razor | The shadow border | `ramp R linear` with stops 0.45 / 0.55 of the lit range (toon preset) | fast and Blender EEVEE |
| Coloured shadow | Tinted shadows, never black or grey | Skin, clothes, ground | Ramp shadow stop in lavender (#E7DDF3 family), as the toon preset | fast and Blender EEVEE |
| Standard view transform | AgX / Filmic mute flat colour | Scene-wide | `render view=Standard` | both |
| Lower saturation | Standard view makes colour stronger | Scene-wide (textures) | `comp looksat hsv sat=0.75` | both |
| Inverted-hull outline | A readable silhouette | Characters and props, not floors | `obj X outline=0.002 ink=<mat>` (2 mm on a 1 m subject); ink warm brown #90766F, not black | fast and Blender; native ink draws black for now |
| Line Art | Inner lines and creases | Characters | `lineart` lines | fast and Blender |
| Rim light | Separates the subject from the background | Hair, shoulders, edges | `mat X rim=0.2` | Blender Cycles; native soon (the toon preset turns it on when it lands) |
| Same shader on the background | Background and character read as one image | Ground, set | Background materials use the same `toon=` ramp | fast and Blender EEVEE |
| One effect only | Halftone, posterize, lens blur: pick one | Post | `comp` lines | partial |

## Lights that change

These values of a light take keys, in every engine, also within the shutter (`spread soft temp blend range` take none):
```
track dim  Lamp.power    linear 0:120 24:0      # watts; a step key switches it
track warm Lamp.color    linear 0:1,1,1 24:1,0.6,0.3   # times temp=
track sun  Day.strength  linear 0:3 48:0.4      # a sun, W/m2 (Day.power is lux)
track open Spot.cone     linear 0:20 24:60      # degrees; Day.angle for the size of a sun
track soft Panel.size    linear 0:0.2 24:2      # metres, or x,y; Lamp.radius for a point or spot
track off  Lamp.vis      step 0:1 24:0
```
Keys that can do nothing (the place of a sun, `cone` on a point light) are named in one line when the scene is loaded. `world` takes no keys.
